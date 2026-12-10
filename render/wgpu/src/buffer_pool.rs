use crate::descriptors::Descriptors;
use crate::globals::{Globals, ViewRegion};
use lru::LruCache;
use std::fmt::{Debug, Formatter};
use std::num::NonZeroUsize;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

fn disable_cache(enabled: &AtomicBool, reason: &str) {
    if enabled.swap(false, Ordering::Relaxed) {
        tracing::error!("Disabling resource cache: {reason}");
    }
}

fn lock_cache<'a, T>(lock: &'a Mutex<T>, enabled: &AtomicBool) -> Option<MutexGuard<'a, T>> {
    if !enabled.load(Ordering::Relaxed) {
        return None;
    }
    match lock.lock() {
        Ok(guard) => Some(guard),
        Err(_) => {
            disable_cache(enabled, "lock poisoned");
            None
        }
    }
}

fn subtract_charge(value: &mut u64, bytes: u64, enabled: &AtomicBool) -> bool {
    if let Some(next) = value.checked_sub(bytes) {
        *value = next;
        true
    } else {
        disable_cache(enabled, "accounting underflow");
        false
    }
}

type Constructor<Type, Description> = Box<dyn Fn(&Descriptors, &Description) -> Type>;

#[derive(Debug, Default)]
struct ActiveCounters {
    bytes: AtomicU64,
    unknown: AtomicU64,
    requested_bytes: AtomicU64,
    texture_creates: AtomicU64,
    upload_bytes: AtomicU64,
}

struct ActiveCharge {
    counters: Arc<ActiveCounters>,
    bytes: Option<u64>,
}

impl ActiveCounters {
    fn charge(self: &Arc<Self>, bytes: Option<u64>) -> ActiveCharge {
        if let Some(bytes) = bytes {
            self.bytes.fetch_add(bytes, Ordering::Relaxed);
            self.requested_bytes.fetch_add(bytes, Ordering::Relaxed);
        } else {
            self.unknown.fetch_add(1, Ordering::Relaxed);
        }
        ActiveCharge { counters: Arc::clone(self), bytes }
    }
}

impl Drop for ActiveCharge {
    fn drop(&mut self) {
        let (counter, amount) = match self.bytes {
            Some(bytes) => (&self.counters.bytes, bytes),
            None => (&self.counters.unknown, 1),
        };
        let mut value = counter.load(Ordering::Relaxed);
        loop {
            match counter.compare_exchange_weak(
                value,
                value.saturating_sub(amount),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => value = current,
            }
        }
    }
}

// Bounds idle logical bytes plus reserved idle-cache slots for borrowed textures.
// This is not a limit on live textures, GPU references, or driver allocation overhead.
pub(crate) const MAX_CACHED_TEXTURE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_IDLE_TEXTURE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_CACHED_READBACK_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IDLE_READBACK_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TEXTURE_KEYS: usize = 512;
const MAX_GLOBALS_KEYS: usize = 128;
const MAX_IDLE_FRAMES: u64 = 90;
/// Background idle lifetime in frames: never below the deferred-destroy
/// safety delay, so per-frame draining stays use-after-destroy safe.
pub(crate) const BACKGROUND_MAX_IDLE_FRAMES: u64 = crate::DEFERRED_DESTROY_FRAMES;
/// Readback buffers are short-lived; age them out faster than textures.
pub(crate) const MAX_READBACK_IDLE_FRAMES: u64 = 30;
/// Vulkan idle-cache bounds: 16 MiB of idle logical bytes, aged out at 30 frames.
const VULKAN_MAX_IDLE_TEXTURE_BYTES: u64 = 16 * 1024 * 1024;
const VULKAN_MAX_IDLE_FRAMES: u64 = 30;

/// Idle-cache bounds for one texture pool.
///
/// The defaults are the DX12 numbers earlier rounds were validated against:
/// 32 MiB of idle logical bytes and 90 idle frames. Vulkan holds 16-64 MiB
/// steady-state textures in the idle cache for the whole 90-frame window, so
/// `vulkan()` tightens both bounds without touching `MAX_CACHED_TEXTURE_BYTES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TexturePoolLimits {
    /// Idle logical bytes kept cached across every pool of one renderer.
    pub max_idle_bytes: u64,
    /// Frames an idle entry may stay cached before it is destroyed.
    pub max_idle_frames: u64,
}

impl Default for TexturePoolLimits {
    fn default() -> Self {
        Self {
            max_idle_bytes: MAX_IDLE_TEXTURE_BYTES,
            max_idle_frames: MAX_IDLE_FRAMES,
        }
    }
}

impl TexturePoolLimits {
    /// Vulkan ages idle textures out at 30 frames and caps idle bytes at 16 MiB.
    /// This only bounds what is kept *idle*: the 128 MiB hard cache cap and the
    /// per-frame allocation limits are unchanged.
    pub(crate) const fn vulkan() -> Self {
        Self {
            max_idle_bytes: VULKAN_MAX_IDLE_TEXTURE_BYTES,
            max_idle_frames: VULKAN_MAX_IDLE_FRAMES,
        }
    }

    /// Background bounds: retain no idle bytes, age idle entries out at
    /// the deferred-destroy safety delay (3 frames, never lower).
    pub(crate) const fn background() -> Self {
        Self {
            max_idle_bytes: 0,
            max_idle_frames: BACKGROUND_MAX_IDLE_FRAMES,
        }
    }
}

#[derive(Debug)]
struct TextureCacheBudget {
    cached_bytes: u64,
    reserved_bytes: u64,
    max_bytes: u64,
}

// wgpu exposes the copy size per block for formats with a known layout. For
// formats with implementation-defined or combined/multiplanar layouts, decline
// to cache rather than undercount. The result excludes driver-specific padding.
fn texture_byte_size(
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
    sample_count: u32,
) -> Option<u64> {
    let (block_width, block_height) = format.block_dimensions();
    let block_bytes = u64::from(format.block_copy_size(None)?);
    u64::from(size.width)
        .div_ceil(u64::from(block_width))
        .checked_mul(u64::from(size.height).div_ceil(u64::from(block_height)))?
        .checked_mul(u64::from(size.depth_or_array_layers))?
        .checked_mul(block_bytes)?
        .checked_mul(u64::from(sample_count))
}

fn create_texture(
    descriptors: &Descriptors,
    key: TextureKey,
) -> (wgpu::Texture, wgpu::TextureView) {
    let label = if cfg!(feature = "render_debug_labels") {
        use std::sync::atomic::AtomicU32;
        static ID_COUNT: AtomicU32 = AtomicU32::new(0);
        create_debug_label!(
            "Pooled texture {}",
            ID_COUNT.fetch_add(1, Ordering::Relaxed)
        )
    } else {
        None
    };
    let texture = descriptors.device.create_texture(&wgpu::TextureDescriptor {
        label: label.as_deref(),
        size: key.size,
        mip_level_count: 1,
        sample_count: key.sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: key.format,
        view_formats: &[key.format],
        usage: key.usage,
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn evict_idle_textures(
    pool: &BufferPool<(wgpu::Texture, wgpu::TextureView), AlwaysCompatible>,
    shared: &mut TextureCacheBudget,
    target_cached: u64,
    evicted: &mut Vec<((wgpu::Texture, wgpu::TextureView), AlwaysCompatible)>,
) {
    let Some(charge) = pool.available.budget.as_ref() else {
        disable_cache(&pool.available.enabled, "texture pool missing budget");
        return;
    };
    let Some(mut available) = lock_cache(&pool.available.available, &pool.available.enabled) else {
        return;
    };
    let frame = pool.available.frame.load(Ordering::Relaxed);
    while shared.cached_bytes > target_cached {
        let Some(idle) = available.pop() else { break };
        let age = frame.wrapping_sub(idle.returned_at);
        let bytes = charge.bytes_for(&idle.item);
        if age >= crate::DEFERRED_DESTROY_FRAMES {
            // Idle past the deferred-destroy safety delay: no in-flight
            // command can still reference the texture, so release the DX12
            // allocation explicitly instead of leaving the committed heap
            // to the process exit.
            idle.item.0.0.destroy();
        } else {
            evicted.push(idle.item);
        }
        if !bytes.is_some_and(|bytes| subtract_charge(&mut shared.cached_bytes, bytes, &pool.available.enabled)) {
            disable_cache(&pool.available.enabled, "invalid cached texture charge");
            break;
        }
    }
}

/// Drops the oldest idle entries until the shared budget is back under
/// `max_idle_bytes`, releasing each entry's cached charge as it goes.
///
/// Generic over the pooled item so the budget arithmetic can be unit-tested
/// without a GPU device; `destroy` releases the backend allocation eagerly.
fn trim_idle_bytes<Type>(
    pools: &[Arc<BufferPool<Type, AlwaysCompatible>>],
    budget: &Arc<Mutex<TextureCacheBudget>>,
    enabled: &Arc<AtomicBool>,
    max_idle_bytes: u64,
    expired: &mut Vec<(Type, AlwaysCompatible)>,
    destroy: impl Fn(&Type),
) {
    let Some(mut shared) = lock_cache(budget, enabled) else {
        return;
    };
    while shared.cached_bytes > max_idle_bytes {
        let mut oldest: Option<(u64, usize, usize)> = None;
        for (pool_index, pool) in pools.iter().enumerate() {
            let frame = pool.available.frame.load(Ordering::Relaxed);
            let Some(available) = lock_cache(&pool.available.available, enabled) else { break };
            for (index, idle) in available.iter().enumerate() {
                let age = frame.wrapping_sub(idle.returned_at);
                if oldest.is_none_or(|(previous, _, _)| age > previous) {
                    oldest = Some((age, pool_index, index));
                }
            }
        }
        if !enabled.load(Ordering::Relaxed) {
            break;
        }
        let Some((age, pool_index, index)) = oldest else { break };
        // Oldest-first selection: if even the oldest idle entry is below
        // the deferred-destroy safety delay, every entry is younger, so
        // leave them all for a later frame instead of destroying early.
        if age < crate::DEFERRED_DESTROY_FRAMES {
            break;
        }
        let pool = &pools[pool_index];
        let Some(mut available) = lock_cache(&pool.available.available, enabled) else {
            break;
        };
        let item = available.remove(index).item;
        let bytes = pool
            .available
            .budget
            .as_ref()
            .and_then(|charge| charge.bytes_for(&item));
        destroy(&item.0);
        expired.push(item);
        if !bytes.is_some_and(|bytes| subtract_charge(&mut shared.cached_bytes, bytes, enabled)) {
            disable_cache(enabled, "invalid cached texture charge");
            break;
        }
    }
}

#[derive(Debug)]
pub struct TexturePool {
    pools: Arc<
        Mutex<
            LruCache<
                TextureKey,
                Arc<BufferPool<(wgpu::Texture, wgpu::TextureView), AlwaysCompatible>>,
            >,
        >,
    >,
    globals_cache: LruCache<GlobalsKey, Arc<Globals>>,
    budget: Arc<Mutex<TextureCacheBudget>>,
    limits: TexturePoolLimits,
    enabled: Arc<AtomicBool>,
    active: Arc<ActiveCounters>,
    background_mode: Arc<AtomicBool>,
    streamed_surfaces: u64,
    streamed_segments: u64,
}

impl Default for TexturePool {
    fn default() -> Self {
        Self::with_budget(Arc::new(Mutex::new(TextureCacheBudget {
            cached_bytes: 0,
            reserved_bytes: 0,
            max_bytes: MAX_CACHED_TEXTURE_BYTES,
        })))
    }
}

impl TexturePool {
    pub fn new() -> Self {
        Default::default()
    }

    fn with_budget(budget: Arc<Mutex<TextureCacheBudget>>) -> Self {
        Self::with_budget_and_limits(budget, TexturePoolLimits::default())
    }

    /// Pool whose idle cache is bounded by `limits` instead of the defaults.
    pub(crate) fn new_with_limits(limits: TexturePoolLimits) -> Self {
        Self::with_budget_and_limits(
            Arc::new(Mutex::new(TextureCacheBudget {
                cached_bytes: 0,
                reserved_bytes: 0,
                max_bytes: MAX_CACHED_TEXTURE_BYTES,
            })),
            limits,
        )
    }

    /// Idle-cache bounds this pool - and every pool sharing its budget - uses.
    #[cfg(test)]
    pub(crate) fn limits(&self) -> TexturePoolLimits {
        self.limits
    }

    /// Enable or disable background idle bounds for this pool (and every
    /// pool sharing its flag via with_shared_budget). Foreground keeps
    /// the configured limits untouched; background retains no idle bytes
    /// and ages entries out at the 3-frame safety delay.
    pub fn set_background_mode(&self, enabled: bool) {
        self.background_mode.store(enabled, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn background_mode(&self) -> bool {
        self.background_mode.load(Ordering::Relaxed)
    }

    pub(crate) fn effective_limits(&self) -> TexturePoolLimits {
        if self.background_mode.load(Ordering::Relaxed) {
            TexturePoolLimits::background()
        } else {
            self.limits
        }
    }

    fn with_budget_and_limits(
        budget: Arc<Mutex<TextureCacheBudget>>,
        limits: TexturePoolLimits,
    ) -> Self {
        Self {
            pools: Arc::new(Mutex::new(LruCache::new(
                NonZeroUsize::new(MAX_TEXTURE_KEYS).unwrap(),
            ))),
            globals_cache: LruCache::new(NonZeroUsize::new(MAX_GLOBALS_KEYS).unwrap()),
            budget,
            limits,
            enabled: Arc::new(AtomicBool::new(true)),
            active: Arc::new(ActiveCounters::default()),
            background_mode: Arc::new(AtomicBool::new(false)),
            streamed_surfaces: 0,
            streamed_segments: 0,
        }
    }

    pub(crate) fn memory_stats(&self) -> (u64, u64) {
        lock_cache(&self.budget, &self.enabled)
            .map_or((0, 0), |budget| (budget.cached_bytes, budget.reserved_bytes))
    }

    pub(crate) fn active_stats(&self) -> (u64, u64) {
        (self.active.bytes.load(Ordering::Relaxed), self.active.unknown.load(Ordering::Relaxed))
    }

    pub(crate) fn take_activity(&self) -> (u64, u64, u64) {
        (self.active.requested_bytes.swap(0, Ordering::Relaxed),
         self.active.texture_creates.swap(0, Ordering::Relaxed),
         self.active.upload_bytes.swap(0, Ordering::Relaxed))
    }

    pub(crate) fn note_upload_bytes(&self, bytes: u64) {
        self.active.upload_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    // Main and offscreen pools belonging to one renderer share this budget.
    pub fn with_shared_budget(&self) -> Self {
        Self {
            pools: Arc::clone(&self.pools),
            globals_cache: LruCache::new(NonZeroUsize::new(MAX_GLOBALS_KEYS).unwrap()),
            budget: Arc::clone(&self.budget),
            limits: self.limits,
            enabled: Arc::clone(&self.enabled),
            active: Arc::clone(&self.active),
            background_mode: Arc::clone(&self.background_mode),
            streamed_surfaces: 0,
            streamed_segments: 0,
        }
    }

    /// Advance all shared texture buckets once per presented frame.
    pub(crate) fn advance_frame(&mut self) {
        let pools: Vec<_> = {
            let guard = match self.pools.lock() {
                Ok(guard) => guard,
                Err(poisoned) => {
                    disable_cache(&self.enabled, "texture pools lock poisoned");
                    poisoned.into_inner()
                }
            };
            guard.iter().map(|(_, pool)| Arc::clone(pool)).collect()
        };
        let mut expired = Vec::new();
        let effective_limits = self.effective_limits();
        let idle_frames = effective_limits.max_idle_frames;
        for pool in &pools {
            for ((texture, _view), _description) in pool.available.advance_frame(idle_frames) {
                // These entries left the pool only because they sat idle for at
                // least `idle_frames` frames; destroying them is safe and lets
                // the DX12 allocator return the committed block.
                texture.destroy();
            }
        }
        trim_idle_bytes(
            &pools,
            &self.budget,
            &self.enabled,
            effective_limits.max_idle_bytes,
            &mut expired,
            |(texture, _view): &(wgpu::Texture, wgpu::TextureView)| texture.destroy(),
        );
        if !self.enabled.load(Ordering::Relaxed) {
            for pool in &pools {
                expired.extend(pool.available.drain_available());
            }
        }
        drop(expired);
    }


    pub(crate) fn note_streamed_surface(&mut self, segments: usize) {
        self.streamed_surfaces += 1;
        self.streamed_segments += segments as u64;
    }

    pub(crate) fn streamed_surfaces(&self) -> u64 {
        self.streamed_surfaces
    }

    pub(crate) fn streamed_segments(&self) -> u64 {
        self.streamed_segments
    }

    pub fn get_texture(
        &mut self,
        descriptors: &Descriptors,
        size: wgpu::Extent3d,
        usage: wgpu::TextureUsages,
        format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> PoolEntry<(wgpu::Texture, wgpu::TextureView), AlwaysCompatible> {
        let key = TextureKey { size, usage, format, sample_count };
        let logical_size = texture_byte_size(size, format, sample_count);
        let mut evicted = Vec::new();
        let mut retired = None;
        let allocation = (|| {
            let bytes = logical_size?;
            let mut pools = lock_cache(&self.pools, &self.enabled)?;
            let mut shared = lock_cache(&self.budget, &self.enabled)?;
            let capacity = shared.max_bytes.checked_sub(shared.reserved_bytes).or_else(|| {
                disable_cache(&self.enabled, "reserved bytes exceed cache budget");
                None
            })?;
            if bytes > shared.max_bytes || (!pools.contains(&key) && bytes > capacity) {
                return None;
            }
            if !pools.contains(&key) {
                let active = Arc::clone(&self.active);
                let new_pool = BufferPool::new_budgeted_with_enabled(
                    Box::new(move |descriptors, _| {
                        active.texture_creates.fetch_add(1, Ordering::Relaxed);
                        create_texture(descriptors, key)
                    }),
                    Arc::clone(&self.budget),
                    Some(bytes),
                    Arc::clone(&self.enabled),
                );
                retired = pools.push(key, Arc::new(new_pool)).map(|(_, pool)| pool);
            }
            let pool = Arc::clone(pools.get(&key)?);
            let reused = {
                let mut available = lock_cache(&pool.available.available, &self.enabled)?;
                available.pop().map(|idle| idle.item)
            };
            let reserved = if let Some(item) = reused {
                if !subtract_charge(&mut shared.cached_bytes, bytes, &self.enabled) {
                    evicted.push(item);
                    return None;
                }
                Some(item)
            } else {
                if bytes <= capacity {
                    let target_cached = capacity - bytes;
                    if let Some(old_pool) = &retired {
                        evict_idle_textures(old_pool, &mut shared, target_cached, &mut evicted);
                    }
                    for (old_key, old_pool) in pools.iter().rev() {
                        if shared.cached_bytes <= target_cached || !self.enabled.load(Ordering::Relaxed) { break; }
                        if *old_key != key {
                            evict_idle_textures(old_pool, &mut shared, target_cached, &mut evicted);
                        }
                    }
                }
                None
            };
            let can_reserve = self.enabled.load(Ordering::Relaxed)
                && bytes <= capacity
                && shared.cached_bytes <= capacity - bytes;
            if can_reserve {
                shared.reserved_bytes += bytes;
                if let Some(charge) = pool.available.budget.as_ref() {
                    charge.reserved_bytes.fetch_add(bytes, Ordering::Relaxed);
                } else {
                    disable_cache(&self.enabled, "texture pool missing budget");
                    return None;
                }
            }
            Some((pool, reserved, can_reserve))
        })();
        // Displaced resources must be released after all pool and budget locks.
        drop(evicted);
        drop(retired);
        let (item, pool, reservation) = if let Some((pool, reused, reserved)) = allocation {
            let reservation = reserved.then(|| Reservation {
                pool: Arc::downgrade(&pool.available),
                bytes: logical_size.unwrap_or(0),
            });
            let item = if let Some((texture, _)) = reused {
                texture
            } else {
                (pool.constructor)(descriptors, &AlwaysCompatible)
            };
            (item, Arc::downgrade(&pool.available), reservation)
        } else {
            self.active.texture_creates.fetch_add(1, Ordering::Relaxed);
            (create_texture(descriptors, key), Weak::new(), None)
        };
        PoolEntry {
            item: Some(item),
            description: AlwaysCompatible,
            pool,
            reservation,
            poisoned: AtomicBool::new(false),
            _active: Some(self.active.charge(logical_size)),
        }
    }

    pub fn get_globals(&mut self, descriptors: &Descriptors, view: ViewRegion) -> Arc<Globals> {
        let key = GlobalsKey { view };
        if let Some(globals) = self.globals_cache.get(&key) {
            return Arc::clone(globals);
        }
        let globals = Arc::new(Globals::new(
            &descriptors.device,
            &descriptors.bind_layouts.globals,
            view,
        ));
        self.globals_cache.put(key, Arc::clone(&globals));
        globals
    }
}

#[derive(Copy, Clone, Debug, Hash, Eq, PartialEq)]
struct TextureKey {
    size: wgpu::Extent3d,
    usage: wgpu::TextureUsages,
    format: wgpu::TextureFormat,
    sample_count: u32,
}

#[derive(Copy, Clone, Debug, Hash, Eq, PartialEq)]
struct GlobalsKey {
    view: ViewRegion,
}

pub trait BufferDescription: Clone + Debug {
    type Cost: Ord;

    /// If the potential buffer represented by this description (`self`)
    /// fits another existing buffer and its description (`other`),
    /// return the cost to use that buffer instead of making a new one.
    ///
    /// Cost is an arbitrary unit, but lower is better.
    /// None means that the other buffer cannot be used in place of this one.
    fn cost_to_use(&self, other: &Self) -> Option<Self::Cost>;
}

#[derive(Clone, Debug)]
pub struct AlwaysCompatible;

impl BufferDescription for AlwaysCompatible {
    type Cost = ();

    fn cost_to_use(&self, _other: &Self) -> Option<()> {
        Some(())
    }
}

#[derive(Debug)]
struct PoolBudget<T> {
    shared: Arc<Mutex<TextureCacheBudget>>,
    reserved_bytes: AtomicU64,
    bytes_per_item: Option<u64>,
    item_bytes: Option<fn(&T) -> u64>,
}

impl<T> PoolBudget<T> {
    fn bytes_for(&self, item: &T) -> Option<u64> {
        self.item_bytes
            .map(|measure| measure(item))
            .or(self.bytes_per_item)
    }
}

struct Idle<T> {
    item: T,
    returned_at: u64,
}

struct PoolInner<T> {
    available: Mutex<Vec<Idle<T>>>,
    frame: AtomicU64,
    enabled: Arc<AtomicBool>,
    budget: Option<PoolBudget<T>>,
}

impl<T> PoolInner<T> {
    // All budgeted operations acquire the shared budget before the pool lock.
    fn with_available<R>(
        &self,
        f: impl FnOnce(&mut Vec<Idle<T>>, Option<(&mut TextureCacheBudget, &PoolBudget<T>)>) -> R,
    ) -> Option<R> {
        if let Some(budget) = &self.budget {
            let mut shared = lock_cache(&budget.shared, &self.enabled)?;
            let mut available = lock_cache(&self.available, &self.enabled)?;
            Some(f(&mut available, Some((&mut shared, budget))))
        } else {
            let mut available = lock_cache(&self.available, &self.enabled)?;
            Some(f(&mut available, None))
        }
    }

    // A poisoned/invalid cache is never reused. Move its entries out while locked,
    // then release the GPU handles after releasing the lock.
    fn drain_available(&self) -> Vec<T> {
        let entries = {
            let mut available = match self.available.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            std::mem::take(&mut *available)
        };
        entries.into_iter().map(|entry| entry.item).collect()
    }



    fn advance_frame(&self, max_idle_frames: u64) -> Vec<T> {
        let frame = self.frame.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let mut expired = self.with_available(|available, mut budget| {
            let mut expired = Vec::new();
            let mut index = 0;
            while index < available.len() {
                if frame.wrapping_sub(available[index].returned_at) >= max_idle_frames {
                    let item = available.swap_remove(index).item;
                    if let Some((shared, charge)) = budget.as_mut()
                        && let Some(bytes) = charge.bytes_for(&item)
                    {
                        subtract_charge(&mut shared.cached_bytes, bytes, &self.enabled);
                    }
                    expired.push(item);
                    if !self.enabled.load(Ordering::Relaxed) { break; }
                } else {
                    index += 1;
                }
            }
            expired
        }).unwrap_or_default();
        if !self.enabled.load(Ordering::Relaxed) {
            expired.extend(self.drain_available());
        }
        expired
    }

    #[cfg(test)]
    fn evict_one_idle(&self) -> Option<T> {
        self.with_available(|available, budget| {
            let item = available.pop()?.item;
            if let Some((shared, charge)) = budget
                && let Some(bytes) = charge.bytes_for(&item)
            {
                subtract_charge(&mut shared.cached_bytes, bytes, &self.enabled);
            }
            Some(item)
        }).flatten()
    }
}

// A reservation promises space in the idle cache, not a GPU allocation limit.
struct Reservation<T> {
    pool: Weak<PoolInner<T>>,
    bytes: u64,
}

impl<T> Drop for Reservation<T> {
    fn drop(&mut self) {
        if self.bytes == 0 { return; }
        if let Some(pool) = self.pool.upgrade()
            && let Some(charge) = &pool.budget
            && let Some(mut shared) = lock_cache(&charge.shared, &pool.enabled)
        {
            let held = charge.reserved_bytes.load(Ordering::Relaxed);
            if let (Some(total), Some(local)) = (
                shared.reserved_bytes.checked_sub(self.bytes),
                held.checked_sub(self.bytes),
            ) {
                shared.reserved_bytes = total;
                charge.reserved_bytes.store(local, Ordering::Relaxed);
            } else {
                disable_cache(&pool.enabled, "reservation underflow");
            }
        }
    }
}

impl<T> Drop for PoolInner<T> {
    fn drop(&mut self) {
        if let Some(budget) = &self.budget {
            let Some(mut shared) = lock_cache(&budget.shared, &self.enabled) else { return };
            let available = match self.available.get_mut() {
                Ok(available) => available,
                Err(_) => { disable_cache(&self.enabled, "pool lock poisoned"); return; }
            };
            let reserved = budget.reserved_bytes.load(Ordering::Relaxed);
            let bytes = available.iter().filter_map(|idle| budget.bytes_for(&idle.item))
                .try_fold(0u64, u64::checked_add);
            if let Some((reserved, cached)) = bytes.and_then(|bytes| {
                Some((shared.reserved_bytes.checked_sub(reserved)?, shared.cached_bytes.checked_sub(bytes)?))
            }) {
                shared.reserved_bytes = reserved;
                shared.cached_bytes = cached;
            } else {
                disable_cache(&self.enabled, "pool drop accounting invalid");
            }
        }
    }
}

pub struct BufferPool<Type, Description: BufferDescription> {
    available: Arc<PoolInner<(Type, Description)>>,
    constructor: Constructor<Type, Description>,
    active: Option<Arc<ActiveCounters>>,
    /// Optional explicit destruction hook, used to release GPU buffers eagerly.
    destroy: Option<fn(&Type)>,
    /// Frames an idle entry may stay cached before it is destroyed.
    idle_frames: u64,
    background_mode: Arc<AtomicBool>,
}

impl<Type, Description: BufferDescription> Debug for BufferPool<Type, Description> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferPool").finish()
    }
}

impl<Type, Description: BufferDescription> BufferPool<Type, Description> {
    pub fn new(constructor: Constructor<Type, Description>) -> Self {
        Self {
            available: Arc::new(PoolInner {
                available: Mutex::new(vec![]),
                frame: AtomicU64::new(0),
                enabled: Arc::new(AtomicBool::new(true)),
                budget: None,
            }),
            constructor,
            active: None,
            destroy: None,
            idle_frames: MAX_IDLE_FRAMES,
            background_mode: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(test)]
    fn new_budgeted(
        constructor: Constructor<Type, Description>,
        shared: Arc<Mutex<TextureCacheBudget>>,
        bytes_per_item: Option<u64>,
    ) -> Self {
        Self::new_budgeted_with_enabled(constructor, shared, bytes_per_item, Arc::new(AtomicBool::new(true)))
    }

    fn new_budgeted_with_enabled(
        constructor: Constructor<Type, Description>,
        shared: Arc<Mutex<TextureCacheBudget>>,
        bytes_per_item: Option<u64>,
        enabled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            available: Arc::new(PoolInner {
                available: Mutex::new(vec![]),
                frame: AtomicU64::new(0),
                enabled,
                budget: Some(PoolBudget {
                    shared,
                    reserved_bytes: AtomicU64::new(0),
                    bytes_per_item,
                    item_bytes: None,
                }),
            }),
            constructor,
            active: None,
            destroy: None,
            idle_frames: MAX_IDLE_FRAMES,
            background_mode: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Limit the total logical bytes of cached and reserved checked-out entries.
    pub fn new_bounded(
        constructor: Constructor<Type, Description>,
        max_bytes: u64,
        item_bytes: fn(&(Type, Description)) -> u64,
    ) -> Self {
        Self {
            available: Arc::new(PoolInner {
                available: Mutex::new(vec![]),
                frame: AtomicU64::new(0),
                enabled: Arc::new(AtomicBool::new(true)),
                budget: Some(PoolBudget {
                    shared: Arc::new(Mutex::new(TextureCacheBudget {
                        cached_bytes: 0,
                        reserved_bytes: 0,
                        max_bytes,
                    })),
                    reserved_bytes: AtomicU64::new(0),
                    bytes_per_item: None,
                    item_bytes: Some(item_bytes),
                }),
            }),
            constructor,
            active: Some(Arc::new(ActiveCounters::default())),
            destroy: None,
            idle_frames: MAX_IDLE_FRAMES,
            background_mode: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Opt into explicit GPU-buffer destruction with a custom idle lifetime.
    pub fn with_buffer_destroy(mut self, destroy: fn(&Type), idle_frames: u64) -> Self {
        self.destroy = Some(destroy);
        self.idle_frames = idle_frames;
        self
    }

    /// Enable or disable background idle bounds. Background retains no
    /// idle bytes and ages entries out at the 3-frame safety delay;
    /// foreground restores the configured idle lifetime/byte cap.
    pub fn set_background_mode(&self, enabled: bool) {
        self.background_mode.store(enabled, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn background_mode(&self) -> bool {
        self.background_mode.load(Ordering::Relaxed)
    }

    fn effective_idle_bounds(&self) -> (u64, u64) {
        if self.background_mode.load(Ordering::Relaxed) {
            (0, BACKGROUND_MAX_IDLE_FRAMES)
        } else {
            (MAX_IDLE_READBACK_BYTES, self.idle_frames)
        }
    }

    #[cfg(test)]
    pub(crate) fn effective_idle_bounds_for_test(&self) -> (u64, u64) {
        self.effective_idle_bounds()
    }

    pub(crate) fn active_bytes(&self) -> u64 {
        self.active.as_ref().map_or(0, |active| active.bytes.load(Ordering::Relaxed))
    }

    pub(crate) fn advance_frame(&self) {
        let (max_idle_bytes, idle_frames) = self.effective_idle_bounds();
        let mut expired = Vec::new();
        for item in self.available.advance_frame(idle_frames) {
            if let Some(destroy) = self.destroy {
                destroy(&item.0);
            } else {
                expired.push(item);
            }
        }
        let _ = self.available.with_available(|available, budget| {
            if let Some((shared, charge)) = budget {
                let frame = self.available.frame.load(Ordering::Relaxed);
                while shared.cached_bytes > max_idle_bytes {
                    let Some((index, _)) = available.iter().enumerate()
                        .max_by_key(|(_, idle)| frame.wrapping_sub(idle.returned_at))
                    else { break };
                    let age = frame.wrapping_sub(available[index].returned_at);
                    // Oldest-first selection: below the safety delay every
                    // remaining entry is younger still; stop trimming here.
                    if age < crate::DEFERRED_DESTROY_FRAMES {
                        break;
                    }
                    let item = available.remove(index).item;
                    let bytes = charge.bytes_for(&item);
                    if let Some(destroy) = self.destroy {
                        destroy(&item.0);
                    } else {
                        expired.push(item);
                    }
                    if !bytes.is_some_and(|bytes| subtract_charge(&mut shared.cached_bytes, bytes, &self.available.enabled)) {
                        disable_cache(&self.available.enabled, "invalid cached buffer charge");
                        break;
                    }
                }
            }
        });
        if !self.available.enabled.load(Ordering::Relaxed) {
            expired.extend(self.available.drain_available());
        }
        drop(expired);
    }


    pub(crate) fn memory_stats(&self) -> (u64, u64) {
        self.available.budget.as_ref().and_then(|budget| {
            lock_cache(&budget.shared, &self.available.enabled)
                .map(|shared| (shared.cached_bytes, shared.reserved_bytes))
        }).unwrap_or((0, 0))
    }

    #[cfg(test)]
    pub(crate) fn cached_bytes(&self) -> u64 {
        self.available.budget.as_ref().map_or(0, |budget| {
            budget.shared.lock().expect("Buffer budget lock poisoned").cached_bytes
        })
    }

    pub fn take(
        &self,
        descriptors: &Descriptors,
        description: Description,
    ) -> PoolEntry<Type, Description> {
        self.take_with(description, |description| {
            (self.constructor)(descriptors, description)
        })
    }

    fn take_with(
        &self,
        description: Description,
        construct: impl FnOnce(&Description) -> Type,
    ) -> PoolEntry<Type, Description> {
        let (mut reused, mut reservation) = self.available.with_available(|available, budget| {
            let mut best: Option<(Description::Cost, usize)> = None;
            for (i, idle) in available.iter().enumerate() {
                if let Some(cost) = description.cost_to_use(&idle.item.1) {
                    if best.as_ref().is_none_or(|(best_cost, _)| &cost < best_cost) {
                        best = Some((cost, i));
                    }
                }
            }
            let Some((_, index)) = best else { return (None, None) };
            let item = available.swap_remove(index).item;
            let reservation = if let Some((shared, charge)) = budget
                && let Some(bytes) = charge.bytes_for(&item)
            {
                if subtract_charge(&mut shared.cached_bytes, bytes, &self.available.enabled)
                    && charge.item_bytes.is_some()
                {
                    shared.reserved_bytes += bytes;
                    charge.reserved_bytes.fetch_add(bytes, Ordering::Relaxed);
                    Some(Reservation { pool: Arc::downgrade(&self.available), bytes })
                } else { None }
            } else { None };
            (Some(item), reservation)
        }).unwrap_or((None, None));
        if !self.available.enabled.load(Ordering::Relaxed) {
            drop(reused.take());
            drop(reservation.take());
            drop(self.available.drain_available());
        }
        let (item, used_description, reservation) = if let Some((item, used_description)) = reused {
            (item, used_description, reservation)
        } else {
            let item = (construct(&description), description);
            let mut evicted = Vec::new();
            let reservation = self.available.with_available(|available, budget| {
                let (shared, charge) = budget?;
                if charge.item_bytes.is_none() { return None; }
                let bytes = charge.bytes_for(&item)?;
                let capacity = shared.max_bytes.checked_sub(shared.reserved_bytes).or_else(|| {
                    disable_cache(&self.available.enabled, "reserved bytes exceed cache budget");
                    None
                })?;
                if bytes > capacity { return None; }
                let target_cached = capacity - bytes;
                let frame = self.available.frame.load(Ordering::Relaxed);
                while shared.cached_bytes > target_cached {
                    let Some((index, _)) = available.iter().enumerate()
                        .max_by_key(|(_, idle)| frame.wrapping_sub(idle.returned_at))
                    else { return None };
                    let old = available.remove(index).item;
                    let old_bytes = charge.bytes_for(&old);
                    evicted.push(old);
                    if !old_bytes.is_some_and(|bytes| subtract_charge(&mut shared.cached_bytes, bytes, &self.available.enabled)) {
                        disable_cache(&self.available.enabled, "invalid cached buffer charge");
                        return None;
                    }
                }
                shared.reserved_bytes += bytes;
                charge.reserved_bytes.fetch_add(bytes, Ordering::Relaxed);
                Some(Reservation { pool: Arc::downgrade(&self.available), bytes })
            }).flatten();
            drop(evicted);
            (item.0, item.1, reservation)
        };
        if !self.available.enabled.load(Ordering::Relaxed) {
            drop(self.available.drain_available());
        }
        let item = (item, used_description);
        let active = self.active.as_ref().map(|active| {
            let bytes = self.available.budget.as_ref().and_then(|budget| budget.bytes_for(&item));
            active.charge(bytes)
        });
        PoolEntry {
            item: Some(item.0),
            description: item.1,
            pool: Arc::downgrade(&self.available),
            reservation,
            poisoned: AtomicBool::new(false),
            _active: active,
        }
    }
}

pub struct PoolEntry<Type, Description: BufferDescription> {
    item: Option<Type>,
    description: Description,
    pool: Weak<PoolInner<(Type, Description)>>,
    reservation: Option<Reservation<(Type, Description)>>,
    poisoned: AtomicBool,
    _active: Option<ActiveCharge>,
}

impl<Type: PartialEq, Description: BufferDescription> PartialEq for PoolEntry<Type, Description> {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.pool, &other.pool) && self.item.eq(&other.item)
    }
}

impl<Type, Description: BufferDescription> Debug for PoolEntry<Type, Description>
where
    Type: Debug,
{
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PoolEntry").field(&self.item).finish()
    }
}

impl<Type, Description: BufferDescription> Drop for PoolEntry<Type, Description> {
    fn drop(&mut self) {
        if std::thread::panicking() || self.poisoned.load(Ordering::Relaxed) {
            return;
        }
        if let Some(item) = self.item.take()
            && let Some(pool) = self.pool.upgrade()
        {
            let mut returned = Some((item, self.description.clone()));
            let _ = pool.with_available(|available, budget| {
                let cache = match budget {
                    Some((budget, charge)) => {
                        let mut valid = true;
                        if let Some(reservation) = &mut self.reservation {
                            let held = charge.reserved_bytes.load(Ordering::Relaxed);
                            if let (Some(total), Some(local)) = (
                                budget.reserved_bytes.checked_sub(reservation.bytes),
                                held.checked_sub(reservation.bytes),
                            ) {
                                budget.reserved_bytes = total;
                                charge.reserved_bytes.store(local, Ordering::Relaxed);
                            } else {
                                disable_cache(&pool.enabled, "reservation underflow on return");
                                valid = false;
                            }
                            reservation.bytes = 0;
                        }
                        let bytes = returned.as_ref().and_then(|item| charge.bytes_for(item));
                        let capacity = budget.max_bytes.checked_sub(budget.cached_bytes)
                            .and_then(|remaining| remaining.checked_sub(budget.reserved_bytes));
                        if valid && let (Some(bytes), Some(capacity)) = (bytes, capacity) {
                            if bytes <= capacity {
                                budget.cached_bytes += bytes;
                                true
                            } else { false }
                        } else {
                            if capacity.is_none() { disable_cache(&pool.enabled, "invalid cache budget on return"); }
                            false
                        }
                    }
                    None => true,
                };
                if cache && let Some(item) = returned.take() {
                    available.push(Idle { item, returned_at: pool.frame.load(Ordering::Relaxed) });
                }
            });
            drop(returned);
            if !pool.enabled.load(Ordering::Relaxed) {
                drop(pool.drain_available());
            }
        }
    }
}

impl<Type, Description: BufferDescription> PoolEntry<Type, Description> {
    pub fn discard(mut self) {
        drop(self.item.take());
    }

    pub fn poison(&self) {
        self.poisoned.store(true, Ordering::Relaxed);
    }
}

impl<Type, Description: BufferDescription> Deref for PoolEntry<Type, Description> {
    type Target = Type;

    fn deref(&self) -> &Self::Target {
        self.item.as_ref().expect("Item should exist until dropped")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    fn budget(max_bytes: u64) -> Arc<Mutex<TextureCacheBudget>> {
        Arc::new(Mutex::new(TextureCacheBudget {
            cached_bytes: 0,
            reserved_bytes: 0,
            max_bytes,
        }))
    }

    fn cached(budget: &Arc<Mutex<TextureCacheBudget>>) -> u64 {
        budget.lock().unwrap().cached_bytes
    }

    fn pool(
        budget: &Arc<Mutex<TextureCacheBudget>>,
        bytes: Option<u64>,
    ) -> BufferPool<usize, AlwaysCompatible> {
        BufferPool::new_budgeted(Box::new(|_, _| 0), Arc::clone(budget), bytes)
    }

    fn readback_pool() -> BufferPool<u64, AlwaysCompatible> {
        BufferPool::new_bounded(
            Box::new(|_, _| 0), MAX_CACHED_READBACK_BYTES, |(bytes, _)| *bytes,
        )
        .with_buffer_destroy(|_| {}, MAX_READBACK_IDLE_FRAMES)
    }

    fn make_reservation(
        pool: &BufferPool<usize, AlwaysCompatible>,
        bytes: u64,
    ) -> Reservation<(usize, AlwaysCompatible)> {
        let charge = pool.available.budget.as_ref().unwrap();
        let mut shared = charge.shared.lock().unwrap();
        assert!(shared.cached_bytes + shared.reserved_bytes + bytes <= shared.max_bytes);
        shared.reserved_bytes += bytes;
        charge.reserved_bytes.fetch_add(bytes, Ordering::Relaxed);
        Reservation {
            pool: Arc::downgrade(&pool.available),
            bytes,
        }
    }

    #[test]
    fn background_mode_drains_idle_within_safety_frames_and_preserves_borrowed() {
        let budget = budget(1024);
        let pool = pool(&budget, Some(8));
        assert_eq!(
            pool.effective_idle_bounds_for_test(),
            (MAX_IDLE_READBACK_BYTES, MAX_IDLE_FRAMES)
        );
        let borrowed = pool.take_with(AlwaysCompatible, |_| 1usize);
        let idle_a = pool.take_with(AlwaysCompatible, |_| 2usize);
        let idle_b = pool.take_with(AlwaysCompatible, |_| 3usize);
        drop(idle_a);
        drop(idle_b);
        assert_eq!(cached(&budget), 16);
        pool.set_background_mode(true);
        assert!(pool.background_mode());
        let (idle_bytes, idle_frames) = pool.effective_idle_bounds_for_test();
        assert_eq!(idle_bytes, 0);
        assert_eq!(idle_frames, BACKGROUND_MAX_IDLE_FRAMES);
        assert!(idle_frames >= crate::DEFERRED_DESTROY_FRAMES);
        // Normal per-frame advance drains everything idle within the
        // safety delay; the borrowed entry is never touched.
        for _ in 0..crate::DEFERRED_DESTROY_FRAMES {
            pool.advance_frame();
        }
        assert_eq!(cached(&budget), 0);
        assert_eq!(*borrowed, 1);
        drop(borrowed);
        assert_eq!(cached(&budget), 8);
        for _ in 0..crate::DEFERRED_DESTROY_FRAMES {
            pool.advance_frame();
        }
        assert_eq!(cached(&budget), 0);
        // Foreground restores the original idle lifetime/byte cap.
        pool.set_background_mode(false);
        assert!(!pool.background_mode());
        assert_eq!(
            pool.effective_idle_bounds_for_test(),
            (MAX_IDLE_READBACK_BYTES, MAX_IDLE_FRAMES)
        );
    }

    #[test]
    fn background_trim_retains_entries_below_safety_age_and_drains_at_safety_age() {
        let budget = budget(1024);
        let pool = pool(&budget, Some(8));
        pool.set_background_mode(true);
        let (idle_bytes, idle_frames) = pool.effective_idle_bounds_for_test();
        assert_eq!(idle_bytes, 0);
        assert_eq!(idle_frames, BACKGROUND_MAX_IDLE_FRAMES);
        assert_eq!(BACKGROUND_MAX_IDLE_FRAMES, crate::DEFERRED_DESTROY_FRAMES);
        let item = pool.take_with(AlwaysCompatible, |_| 7usize);
        drop(item);
        // Just returned (age 0): retained despite the zero byte cap.
        assert_eq!(cached(&budget), 8);
        assert_eq!(pool.available.available.lock().unwrap().len(), 1);
        // Age 1: still below the safety delay, never removed/destroyed.
        pool.advance_frame();
        assert_eq!(cached(&budget), 8);
        assert_eq!(pool.available.available.lock().unwrap().len(), 1);
        // Age 2: still below the safety delay.
        pool.advance_frame();
        assert_eq!(cached(&budget), 8);
        assert_eq!(pool.available.available.lock().unwrap().len(), 1);
        // Age 3 == DEFERRED_DESTROY_FRAMES: safe to drain now.
        pool.advance_frame();
        assert_eq!(cached(&budget), 0);
        assert_eq!(pool.available.available.lock().unwrap().len(), 0);
    }

    #[test]
    fn texture_pool_background_bounds_zero_bytes_safe_frames_and_shared() {
        let first = TexturePool::new();
        let second = first.with_shared_budget();
        assert_eq!(first.effective_limits(), TexturePoolLimits::default());
        first.set_background_mode(true);
        assert!(first.background_mode());
        assert!(second.background_mode());
        let effective = second.effective_limits();
        assert_eq!(effective.max_idle_bytes, 0);
        assert_eq!(effective.max_idle_frames, BACKGROUND_MAX_IDLE_FRAMES);
        assert!(effective.max_idle_frames >= crate::DEFERRED_DESTROY_FRAMES);
        first.set_background_mode(false);
        assert!(!second.background_mode());
        assert_eq!(second.effective_limits(), TexturePoolLimits::default());
        let vulkan = TexturePool::new_with_limits(TexturePoolLimits::vulkan());
        vulkan.set_background_mode(true);
        assert_eq!(vulkan.effective_limits().max_idle_bytes, 0);
        assert_eq!(vulkan.effective_limits().max_idle_frames, BACKGROUND_MAX_IDLE_FRAMES);
        vulkan.set_background_mode(false);
        assert_eq!(vulkan.effective_limits(), TexturePoolLimits::vulkan());
    }
    #[test]
    fn active_bytes_include_unreserved_discard_and_outlive_pool() {
        let pool = BufferPool::new_bounded(Box::new(|_, _| 0u64), 10, |(bytes, _): &(u64, AlwaysCompatible)| *bytes);
        let counters = Arc::clone(pool.active.as_ref().unwrap());
        let reserved = pool.take_with(AlwaysCompatible, |_| 8);
        let oversized = pool.take_with(AlwaysCompatible, |_| 12);
        assert_eq!(pool.active_bytes(), 20);
        reserved.discard();
        assert_eq!(pool.active_bytes(), 12);
        drop(pool);
        assert_eq!(counters.bytes.load(Ordering::Relaxed), 12);
        drop(oversized);
        assert_eq!(counters.bytes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn texture_counters_are_shared_and_track_unknown_items() {
        let first = TexturePool::new();
        let second = first.with_shared_budget();
        assert!(Arc::ptr_eq(&first.active, &second.active));
        let known = first.active.charge(Some(42));
        let unknown = second.active.charge(None);
        assert_eq!(first.active_stats(), (42, 1));
        drop(known);
        drop(first);
        assert_eq!(second.active_stats(), (0, 1));
        drop(unknown);
        assert_eq!(second.active_stats(), (0, 0));
    }

    #[test]
    fn poisoned_budget_disables_cache_and_drops_without_panicking() {
        let pool = readback_pool();
        let entry = pool.take_with(AlwaysCompatible, |_| 8);
        let shared = Arc::clone(&pool.available.budget.as_ref().unwrap().shared);
        let _ = thread::spawn(move || {
            let _guard = shared.lock().unwrap();
            panic!("poison budget");
        }).join();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(entry))).is_ok());
        assert!(!pool.available.enabled.load(Ordering::Relaxed));
        assert_eq!(pool.active_bytes(), 0);
        let fresh = pool.take_with(AlwaysCompatible, |_| 9);
        assert_eq!(pool.active_bytes(), 9);
        drop(fresh);
        assert_eq!(pool.active_bytes(), 0);
    }

    #[test]
    fn invalid_reservation_during_unwind_disables_cache_without_double_panic() {
        let pool = readback_pool();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _entry = pool.take_with(AlwaysCompatible, |_| 8);
            pool.available.budget.as_ref().unwrap().shared.lock().unwrap().reserved_bytes = 0;
            panic!("simulate failure while borrowed");
        }));
        assert!(result.is_err());
        assert!(!pool.available.enabled.load(Ordering::Relaxed));
        assert_eq!(pool.active_bytes(), 0);
    }

    #[test]
    fn invalid_cached_charge_does_not_reuse_item() {
        let pool = readback_pool();
        drop(pool.take_with(AlwaysCompatible, |_| 8));
        pool.available.budget.as_ref().unwrap().shared.lock().unwrap().cached_bytes = 0;
        let entry = pool.take_with(AlwaysCompatible, |_| 9);
        assert_eq!(*entry, 9);
        assert_eq!(pool.active_bytes(), 9);
        assert!(!pool.available.enabled.load(Ordering::Relaxed));
    }

    #[test]
    fn invalid_cached_charge_is_safe_when_pool_drops() {
        let pool = readback_pool();
        drop(pool.take_with(AlwaysCompatible, |_| 8));
        let enabled = Arc::clone(&pool.available.enabled);
        pool.available.budget.as_ref().unwrap().shared.lock().unwrap().cached_bytes = 0;
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(pool))).is_ok());
        assert!(!enabled.load(Ordering::Relaxed));
    }

    #[test]
    fn discarded_entries_release_reservations_without_caching() {
        let pool = readback_pool();
        let entry = pool.take_with(AlwaysCompatible, |_| 1024);
        assert_eq!(pool.memory_stats(), (0, 1024));
        entry.discard();
        assert_eq!(pool.memory_stats(), (0, 0));
        let entry = pool.take_with(AlwaysCompatible, |_| 512);
        entry.poison();
        drop(entry);
        assert_eq!(pool.memory_stats(), (0, 0));
    }

    #[test]
    fn reservations_become_cache_entries_and_release_on_unwind() {
        let budget = budget(16);
        let pool = pool(&budget, Some(8));
        let reservation = make_reservation(&pool, 8);
        let entry = PoolEntry {
            item: Some(7),
            description: AlwaysCompatible,
            pool: Arc::downgrade(&pool.available),
            reservation: Some(reservation),
            poisoned: AtomicBool::new(false),
            _active: None,
        };
        assert_eq!(budget.lock().unwrap().reserved_bytes, 8);
        drop(entry);
        assert_eq!(cached(&budget), 8);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 0);
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = make_reservation(&pool, 8);
            panic!("simulated texture creation failure");
        }));
        assert!(failed.is_err());
        assert_eq!(cached(&budget), 8);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 0);
    }

    #[test]
    fn evicted_pool_releases_reservations_without_double_charge() {
        let budget = budget(16);
        let pool = pool(&budget, Some(8));
        let reservation = make_reservation(&pool, 8);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 8);
        drop(pool);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 0);
        drop(reservation);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 0);
    }

    #[test]
    fn idle_expiry_tracks_each_return_and_preserves_borrowed_entries() {
        let budget = budget(32);
        let pool = pool(&budget, Some(8));
        let first = pool.take_with(AlwaysCompatible, |_| 1);
        let borrowed = pool.take_with(AlwaysCompatible, |_| 2);
        drop(first);
        for _ in 0..(MAX_IDLE_FRAMES - 1) { pool.advance_frame(); }
        assert_eq!(cached(&budget), 8);
        let reused = pool.take_with(AlwaysCompatible, |_| 3);
        assert_eq!(*reused, 1);
        drop(reused);
        for _ in 0..(MAX_IDLE_FRAMES - 1) { pool.advance_frame(); }
        assert_eq!(cached(&budget), 8);
        pool.advance_frame();
        assert_eq!(cached(&budget), 0);
        assert_eq!(*borrowed, 2);
        drop(borrowed);
        assert_eq!(cached(&budget), 8);
        for _ in 0..MAX_IDLE_FRAMES { pool.advance_frame(); }
        assert_eq!(cached(&budget), 0);
    }

    #[test]
    fn evict_idle_preserves_checked_out_entries_and_accounting() {
        let budget = budget(16);
        let pool = pool(&budget, Some(8));
        let idle = pool.take_with(AlwaysCompatible, |_| 1);
        let borrowed = pool.take_with(AlwaysCompatible, |_| 2);
        drop(idle);
        assert_eq!(cached(&budget), 8);
        assert_eq!(
            pool.available.evict_one_idle().map(|(value, _)| value),
            Some(1)
        );
        assert_eq!(cached(&budget), 0);
        assert!(pool.available.evict_one_idle().is_none());
        assert_eq!(*borrowed, 2);
        drop(borrowed);
        assert_eq!(cached(&budget), 8);
    }

    #[test]
    fn multiple_instances_checkout_and_shared_budget() {
        let budget = budget(24);
        let first = pool(&budget, Some(8));
        let second = pool(&budget, Some(8));
        let a = first.take_with(AlwaysCompatible, |_| 1);
        let b = first.take_with(AlwaysCompatible, |_| 2);
        let c = first.take_with(AlwaysCompatible, |_| 3);
        let d = second.take_with(AlwaysCompatible, |_| 4);
        drop(a);
        drop(b);
        drop(c);
        assert_eq!(cached(&budget), 24);
        drop(d);
        assert_eq!(cached(&budget), 24);
        let reused = first.take_with(AlwaysCompatible, |_| panic!("should reuse"));
        assert_eq!(cached(&budget), 16);
        let other = second.take_with(AlwaysCompatible, |_| 5);
        drop(other);
        assert_eq!(cached(&budget), 24);
        drop(reused);
        assert_eq!(cached(&budget), 24);
        drop(first);
        assert_eq!(cached(&budget), 8);
        drop(second);
        assert_eq!(cached(&budget), 0);
    }

    #[test]
    fn oversize_unknown_and_dropped_pool_are_not_cached() {
        let budget = budget(8);
        let oversized = pool(&budget, Some(9));
        let unknown = pool(&budget, None);
        drop(oversized.take_with(AlwaysCompatible, |_| 1));
        drop(unknown.take_with(AlwaysCompatible, |_| 2));
        assert_eq!(cached(&budget), 0);
        let normal = pool(&budget, Some(8));
        let returned = normal.take_with(AlwaysCompatible, |_| 3);
        drop(normal);
        drop(returned);
        assert_eq!(cached(&budget), 0);
    }

    #[test]
    fn readback_pool_caps_idle_bytes_and_expires_idle_frames() {
        assert_eq!(MAX_CACHED_READBACK_BYTES, 32 * 1024 * 1024);
        assert_eq!(MAX_IDLE_READBACK_BYTES, 4 * 1024 * 1024);
        assert_eq!(MAX_READBACK_IDLE_FRAMES, 30);
        let pool = readback_pool();
        let oversized_idle = pool.take_with(AlwaysCompatible, |_| 6 * 1024 * 1024);
        drop(oversized_idle);
        assert_eq!(pool.cached_bytes(), 6 * 1024 * 1024);
        // Ages 1 and 2 are below the deferred-destroy safety delay: the
        // oversized idle entry is retained, never destroyed early.
        pool.advance_frame();
        assert_eq!(pool.cached_bytes(), 6 * 1024 * 1024);
        pool.advance_frame();
        assert_eq!(pool.cached_bytes(), 6 * 1024 * 1024);
        // Age 3 == DEFERRED_DESTROY_FRAMES: safe to trim over the cap.
        pool.advance_frame();
        assert_eq!(pool.cached_bytes(), 0);
        let retained = pool.take_with(AlwaysCompatible, |_| 3 * 1024 * 1024);
        drop(retained);
        for _ in 0..(MAX_READBACK_IDLE_FRAMES - 1) {
            pool.advance_frame();
        }
        assert_eq!(pool.cached_bytes(), 3 * 1024 * 1024);
        pool.advance_frame();
        assert_eq!(pool.cached_bytes(), 0);
    }

    #[test]
    fn readback_active_reservations_share_the_total_budget() {
        let pool = readback_pool();
        let budget = Arc::clone(&pool.available.budget.as_ref().unwrap().shared);
        let first = pool.take_with(AlwaysCompatible, |_| 20 * 1024 * 1024);
        let second = pool.take_with(AlwaysCompatible, |_| 12 * 1024 * 1024);
        let temporary = pool.take_with(AlwaysCompatible, |_| 4 * 1024 * 1024);
        assert_eq!(budget.lock().unwrap().reserved_bytes, MAX_CACHED_READBACK_BYTES);
        drop(temporary);
        assert_eq!(pool.cached_bytes(), 0);
        drop(first);
        assert_eq!(pool.cached_bytes(), 20 * 1024 * 1024);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 12 * 1024 * 1024);
        let reused = pool.take_with(AlwaysCompatible, |_| panic!("should reuse"));
        assert_eq!(*reused, 20 * 1024 * 1024);
        assert_eq!(budget.lock().unwrap().reserved_bytes, MAX_CACHED_READBACK_BYTES);
        drop(reused);
        drop(second);
    }

    #[test]
    fn normal_buffer_pool_remains_unbudgeted() {
        let normal = BufferPool::new(Box::new(|_, _| 0usize));
        let a = normal.take_with(AlwaysCompatible, |_| 1);
        let b = normal.take_with(AlwaysCompatible, |_| 2);
        drop(a);
        drop(b);
        let a = normal.take_with(AlwaysCompatible, |_| panic!("should reuse"));
        let b = normal.take_with(AlwaysCompatible, |_| panic!("should reuse"));
        assert_eq!((*a, *b), (1, 2));
    }

    #[test]
    fn format_size_covers_blocks_layers_samples_and_overflow() {
        let size = wgpu::Extent3d {
            width: 5,
            height: 7,
            depth_or_array_layers: 2,
        };
        assert_eq!(
            texture_byte_size(size, wgpu::TextureFormat::Rgba16Float, 4),
            Some(5 * 7 * 2 * 8 * 4)
        );
        assert_eq!(
            texture_byte_size(size, wgpu::TextureFormat::Stencil8, 1),
            Some(5 * 7 * 2)
        );
        assert_eq!(
            texture_byte_size(size, wgpu::TextureFormat::Bc1RgbaUnorm, 1),
            Some(2 * 2 * 2 * 8)
        );
        assert_eq!(
            texture_byte_size(size, wgpu::TextureFormat::Depth24Plus, 1),
            None
        );
        let huge = wgpu::Extent3d {
            width: u32::MAX,
            height: u32::MAX,
            depth_or_array_layers: u32::MAX,
        };
        assert_eq!(
            texture_byte_size(huge, wgpu::TextureFormat::Rgba16Float, 4),
            None
        );
    }

    #[test]
    fn renderer_pools_share_their_budget_but_other_renderers_do_not() {
        let first = TexturePool::new();
        let second = first.with_shared_budget();
        let other_renderer = TexturePool::new();
        assert!(Arc::ptr_eq(&first.budget, &second.budget));
        assert!(Arc::ptr_eq(&first.pools, &second.pools));
        assert!(!Arc::ptr_eq(&first.budget, &other_renderer.budget));
        assert!(!Arc::ptr_eq(&first.pools, &other_renderer.pools));
        assert_eq!(first.budget.lock().unwrap().max_bytes, 128 * 1024 * 1024);
        assert_eq!(MAX_IDLE_TEXTURE_BYTES, 32 * 1024 * 1024);
    }

    #[test]
    fn texture_pool_limits_default_to_dx12_and_tighten_for_vulkan() {
        // Defaults are unchanged, so every existing DX12 expectation holds.
        let default = TexturePoolLimits::default();
        assert_eq!(default.max_idle_bytes, 32 * 1024 * 1024);
        assert_eq!(default.max_idle_frames, 90);
        assert_eq!(TexturePool::new().limits(), default);

        // Vulkan only tightens the idle residency bounds.
        let vulkan = TexturePoolLimits::vulkan();
        assert_eq!(vulkan.max_idle_bytes, 16 * 1024 * 1024);
        assert_eq!(vulkan.max_idle_frames, 30);

        let pool = TexturePool::new_with_limits(vulkan);
        assert_eq!(pool.limits(), vulkan);
        // The hard cache cap and the budget stay at 128 MiB.
        assert_eq!(MAX_CACHED_TEXTURE_BYTES, 128 * 1024 * 1024);
        assert_eq!(pool.budget.lock().unwrap().max_bytes, MAX_CACHED_TEXTURE_BYTES);

        // The offscreen pool shares the budget and keeps the same bounds.
        let offscreen = pool.with_shared_budget();
        assert_eq!(offscreen.limits(), vulkan);
        assert!(Arc::ptr_eq(&pool.budget, &offscreen.budget));
        assert!(Arc::ptr_eq(&pool.pools, &offscreen.pools));
    }

    #[test]
    fn custom_idle_byte_bound_trims_to_sixteen_mib() {
        let limits = TexturePoolLimits::vulkan();
        let budget = budget(64 * 1024 * 1024);
        let shared_pool = Arc::new(pool(&budget, Some(4 * 1024 * 1024)));
        // Eight idle 4 MiB entries: 32 MiB cached, which is the DX12 idle cap.
        // Hold every checkout at once: dropping each entry before the next
        // checkout would just reuse the same idle entry.
        let held: Vec<_> = (0..8)
            .map(|index| shared_pool.take_with(AlwaysCompatible, |_| index))
            .collect();
        drop(held);
        assert_eq!(cached(&budget), 32 * 1024 * 1024);

        // Trimming respects the deferred-destroy safety delay: age the
        // idle entries to the safety boundary first (still below the
        // 30-frame expiry bound, so advancing alone expires nothing).
        for _ in 0..crate::DEFERRED_DESTROY_FRAMES {
            let _ = shared_pool.available.advance_frame(limits.max_idle_frames);
        }

        let mut expired = Vec::new();
        trim_idle_bytes(
            std::slice::from_ref(&shared_pool),
            &budget,
            &shared_pool.available.enabled,
            limits.max_idle_bytes,
            &mut expired,
            |_: &usize| {},
        );
        assert_eq!(cached(&budget), 16 * 1024 * 1024);
        assert_eq!(shared_pool.available.available.lock().unwrap().len(), 4);
        assert_eq!(expired.len(), 4);

        // Already under the bound: nothing else is evicted.
        expired.clear();
        trim_idle_bytes(
            std::slice::from_ref(&shared_pool),
            &budget,
            &shared_pool.available.enabled,
            limits.max_idle_bytes,
            &mut expired,
            |_: &usize| {},
        );
        assert_eq!(cached(&budget), 16 * 1024 * 1024);
        assert!(expired.is_empty());
    }

    #[test]
    fn custom_idle_frames_expire_after_thirty_frames() {
        let limits = TexturePoolLimits::vulkan();
        let budget = budget(16 * 1024 * 1024);
        let shared_pool = Arc::new(pool(&budget, Some(4 * 1024 * 1024)));
        drop(shared_pool.take_with(AlwaysCompatible, |_| 1));
        assert_eq!(cached(&budget), 4 * 1024 * 1024);
        // The texture pool passes its own `max_idle_frames` to the bucket.
        for _ in 0..(limits.max_idle_frames - 1) {
            assert!(shared_pool
                .available
                .advance_frame(limits.max_idle_frames)
                .is_empty());
        }
        assert_eq!(cached(&budget), 4 * 1024 * 1024);
        assert_eq!(
            shared_pool
                .available
                .advance_frame(limits.max_idle_frames)
                .len(),
            1
        );
        assert_eq!(cached(&budget), 0);
    }

    #[test]
    fn concurrent_returns_and_checkouts_keep_accounting_consistent() {
        let budget = budget(16 * 8);
        let first = pool(&budget, Some(8));
        let second = pool(&budget, Some(8));
        let barrier = Arc::new(Barrier::new(5));
        let mut threads = Vec::new();
        for _ in 0..4 {
            let entries: Vec<_> = (0..32)
                .map(|i| first.take_with(AlwaysCompatible, |_| i))
                .collect();
            let barrier = Arc::clone(&barrier);
            threads.push(thread::spawn(move || {
                barrier.wait();
                drop(entries);
            }));
        }
        barrier.wait();
        for i in 0..1000 {
            drop(second.take_with(AlwaysCompatible, |_| i));
        }
        for thread in threads {
            thread.join().unwrap();
        }
        let first_count = first.available.available.lock().unwrap().len() as u64;
        let second_count = second.available.available.lock().unwrap().len() as u64;
        assert_eq!(cached(&budget), (first_count + second_count) * 8);
        assert!(cached(&budget) <= 16 * 8);
        drop(first);
        drop(second);
        assert_eq!(cached(&budget), 0);
    }

    #[test]
    fn lru_eviction_releases_idle_charge_but_preserves_borrowed_items() {
        let budget = budget(16);
        let mut pools = LruCache::new(NonZeroUsize::new(1).unwrap());
        let first = pool(&budget, Some(8));
        let idle = first.take_with(AlwaysCompatible, |_| 1);
        let borrowed = first.take_with(AlwaysCompatible, |_| 2);
        drop(idle);
        pools.put(1, first);
        assert_eq!(cached(&budget), 8);
        pools.put(2, pool(&budget, Some(8)));
        assert_eq!(cached(&budget), 0);
        assert_eq!(*borrowed, 2);
        drop(borrowed);
        assert_eq!(cached(&budget), 0);
        let texture_pool = TexturePool::new();
        assert_eq!(
            texture_pool.pools.lock().unwrap().cap().get(),
            MAX_TEXTURE_KEYS
        );
        assert_eq!(texture_pool.globals_cache.cap().get(), MAX_GLOBALS_KEYS);
    }

    #[test]
    fn rejected_items_are_dropped_after_locks_are_released() {
        struct CheckLocks {
            shared: Arc<Mutex<TextureCacheBudget>>,
            available: Weak<PoolInner<(CheckLocks, AlwaysCompatible)>>,
        }
        impl Drop for CheckLocks {
            fn drop(&mut self) {
                assert!(self.shared.try_lock().is_ok());
                if let Some(pool) = self.available.upgrade() {
                    assert!(pool.available.try_lock().is_ok());
                }
            }
        }
        let shared = budget(0);
        let pool = BufferPool::new_budgeted(
            Box::new(|_, _| panic!("unused")),
            Arc::clone(&shared),
            Some(8),
        );
        let item = pool.take_with(AlwaysCompatible, |_| CheckLocks {
            shared: Arc::clone(&shared),
            available: Arc::downgrade(&pool.available),
        });
        drop(item);
        assert_eq!(cached(&shared), 0);
    }

    #[test]
    fn panicking_entries_are_discarded_instead_of_reused() {
        let cache = budget(8);
        let pool = pool(&cache, Some(8));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _entry = pool.take_with(AlwaysCompatible, |_| 1);
            panic!("simulated failed readback");
        }));
        assert!(result.is_err());
        assert_eq!(cached(&cache), 0);

        let fresh = pool.take_with(AlwaysCompatible, |_| 2);
        assert_eq!(*fresh, 2);
        drop(fresh);
        assert_eq!(cached(&cache), 8);
    }

    #[test]
    fn variable_sized_entries_charge_the_actual_cached_resource() {
        #[derive(Clone, Debug)]
        struct Size(u64);

        impl BufferDescription for Size {
            type Cost = u64;

            fn cost_to_use(&self, other: &Self) -> Option<u64> {
                other.0.checked_sub(self.0)
            }
        }

        let pool =
            BufferPool::new_bounded(Box::new(|_, _| 0u64), 64, |(allocated, _): &(u64, Size)| {
                *allocated
            });
        let budget = Arc::clone(&pool.available.budget.as_ref().unwrap().shared);
        drop(pool.take_with(Size(48), |_| 48));
        assert_eq!(cached(&budget), 48);

        // Reusing a larger item for a smaller request still charges its actual size.
        let reused = pool.take_with(Size(16), |_| panic!("should reuse"));
        assert_eq!(*reused, 48);
        assert_eq!(cached(&budget), 0);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 48);
        drop(pool.take_with(Size(32), |_| 32));
        assert_eq!(cached(&budget), 0);
        drop(reused);
        assert_eq!(cached(&budget), 48);

        drop(pool.take_with(Size(65), |_| 65));
        assert_eq!(cached(&budget), 48);
        let smaller = pool.take_with(Size(31), |_| panic!("should reuse"));
        assert_eq!(*smaller, 48);
        drop(smaller);
        let larger = pool.take_with(Size(49), |_| 49);
        assert_eq!(cached(&budget), 0);
        assert_eq!(budget.lock().unwrap().reserved_bytes, 49);
        drop(larger);
        assert_eq!(cached(&budget), 49);
        drop(pool);
        assert_eq!(cached(&budget), 0);
    }

    #[test]
    fn rejected_items_drop_and_a_borrow_survives_eviction() {
        #[derive(Debug)]
        struct CountDrop(Arc<AtomicUsize>);
        impl Drop for CountDrop {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let drops = Arc::new(AtomicUsize::new(0));
        let budget = budget(8);
        let p = BufferPool::new_budgeted(
            Box::new(|_, _| panic!("unused")),
            Arc::clone(&budget),
            Some(8),
        );
        let a = p.take_with(AlwaysCompatible, |_| CountDrop(Arc::clone(&drops)));
        let b = p.take_with(AlwaysCompatible, |_| CountDrop(Arc::clone(&drops)));
        drop(a);
        drop(b);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        let borrowed = p.take_with(AlwaysCompatible, |_| panic!("should reuse"));
        assert_eq!(cached(&budget), 0);
        drop(p);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        drop(borrowed);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }
}
