use crate::descriptors::Descriptors;
use crate::globals::{Globals, ViewRegion};
use lru::LruCache;
use std::fmt::{Debug, Formatter};
use std::num::NonZeroUsize;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

type Constructor<Type, Description> = Box<dyn Fn(&Descriptors, &Description) -> Type>;

// Bounds idle logical bytes plus reserved idle-cache slots for borrowed textures.
// This is not a limit on live textures, GPU references, or driver allocation overhead.
pub(crate) const MAX_CACHED_TEXTURE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_IDLE_TEXTURE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_CACHED_READBACK_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IDLE_READBACK_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TEXTURE_KEYS: usize = 512;
const MAX_GLOBALS_KEYS: usize = 128;
const MAX_IDLE_FRAMES: u64 = 90;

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
    let charge = pool
        .available
        .budget
        .as_ref()
        .expect("Texture pool must have a budget");
    let mut available = pool.available.available.lock().expect("Pool lock poisoned");
    while shared.cached_bytes > target_cached {
        let Some(idle) = available.pop() else { break };
        let item = idle.item;
        let bytes = charge
            .bytes_for(&item)
            .expect("Cached texture must have a known size");
        shared.cached_bytes = shared
            .cached_bytes
            .checked_sub(bytes)
            .expect("Pool charge underflow");
        evicted.push(item);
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
        Self {
            pools: Arc::new(Mutex::new(LruCache::new(
                NonZeroUsize::new(MAX_TEXTURE_KEYS).unwrap(),
            ))),
            globals_cache: LruCache::new(NonZeroUsize::new(MAX_GLOBALS_KEYS).unwrap()),
            budget,
            streamed_surfaces: 0,
            streamed_segments: 0,
        }
    }

    pub(crate) fn memory_stats(&self) -> (u64, u64) {
        let budget = self.budget.lock().expect("Texture budget lock poisoned");
        (budget.cached_bytes, budget.reserved_bytes)
    }

    // Main and offscreen pools belonging to one renderer share this budget.
    pub fn with_shared_budget(&self) -> Self {
        Self {
            pools: Arc::clone(&self.pools),
            globals_cache: LruCache::new(NonZeroUsize::new(MAX_GLOBALS_KEYS).unwrap()),
            budget: Arc::clone(&self.budget),
            streamed_surfaces: 0,
            streamed_segments: 0,
        }
    }

    /// Advance all shared texture buckets once per presented frame.
    pub(crate) fn advance_frame(&mut self) {
        let mut expired = Vec::new();
        {
            let pools = self.pools.lock().expect("Texture pools lock poisoned");
            for (_, pool) in pools.iter() {
                expired.extend(pool.available.advance_frame());
            }

            // Compare ages rather than absolute frame counters: each bucket starts
            // counting when it is created. Hold the budget lock while choosing
            // and removing entries so concurrent returns cannot invalidate indices.
            let mut shared = self.budget.lock().expect("Texture budget lock poisoned");
            while shared.cached_bytes > MAX_IDLE_TEXTURE_BYTES {
                let mut oldest_age = None::<u64>;
                let mut oldest = None;
                for (_, pool) in pools.iter() {
                    let frame = pool.available.frame.load(Ordering::Relaxed);
                    let available = pool.available.available.lock().expect("Pool lock poisoned");
                    for (index, idle) in available.iter().enumerate() {
                        let age = frame.wrapping_sub(idle.returned_at);
                        if oldest_age.is_none_or(|previous| age > previous) {
                            oldest_age = Some(age);
                            oldest = Some((pool, index));
                        }
                    }
                }
                let Some((pool, index)) = oldest else { break };
                let mut available = pool.available.available.lock().expect("Pool lock poisoned");
                let item = available.remove(index).item;
                let bytes = pool.available.budget.as_ref()
                    .expect("Texture pool must have a budget")
                    .bytes_for(&item)
                    .expect("Cached texture must have a known size");
                shared.cached_bytes = shared.cached_bytes.checked_sub(bytes).expect("Pool charge underflow");
                expired.push(item);
            }
        }
        // Drop GPU handles after the pools, budget and entry locks have been released.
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
        let key = TextureKey {
            size,
            usage,
            format,
            sample_count,
        };
        let max_bytes = self
            .budget
            .lock()
            .expect("Texture budget lock poisoned")
            .max_bytes;
        let Some(bytes) =
            texture_byte_size(size, format, sample_count).filter(|bytes| *bytes <= max_bytes)
        else {
            // Uncacheable textures must not occupy an LRU key or evict useful entries.
            return PoolEntry {
                item: Some(create_texture(descriptors, key)),
                description: AlwaysCompatible,
                pool: Weak::new(),
                reservation: None,
            };
        };

        let mut evicted = Vec::new();
        let mut retired = None;
        let allocation = {
            let mut pools = self.pools.lock().expect("Texture pools lock poisoned");
            let cannot_insert = !pools.contains(&key) && {
                let shared = self.budget.lock().expect("Texture budget lock poisoned");
                bytes > shared.max_bytes - shared.reserved_bytes
            };
            if cannot_insert {
                None
            } else {
                if !pools.contains(&key) {
                    let new_pool = BufferPool::new_budgeted(
                        Box::new(move |descriptors, _| create_texture(descriptors, key)),
                        Arc::clone(&self.budget),
                        Some(bytes),
                    );
                    // Keep displaced pools alive until all locks have been released.
                    retired = pools.push(key, Arc::new(new_pool)).map(|(_, pool)| pool);
                }
                let pool = Arc::clone(pools.get(&key).expect("Texture pool was just inserted"));
                let mut shared = self.budget.lock().expect("Texture budget lock poisoned");
                let reused = pool
                    .available
                    .available
                    .lock()
                    .expect("Pool lock poisoned")
                    .pop()
                    .map(|idle| idle.item);
                let reserved = if reused.is_some() {
                    shared.cached_bytes = shared
                        .cached_bytes
                        .checked_sub(bytes)
                        .expect("Pool charge underflow");
                    true
                } else if bytes <= shared.max_bytes - shared.reserved_bytes {
                    let target_cached = shared.max_bytes - shared.reserved_bytes - bytes;
                    if let Some(old_pool) = &retired {
                        evict_idle_textures(old_pool, &mut shared, target_cached, &mut evicted);
                    }
                    for (old_key, old_pool) in pools.iter().rev() {
                        if shared.cached_bytes <= target_cached {
                            break;
                        }
                        if *old_key != key {
                            evict_idle_textures(old_pool, &mut shared, target_cached, &mut evicted);
                        }
                    }
                    shared.cached_bytes <= target_cached
                } else {
                    // The concurrent working set exceeds the cache budget; keep this
                    // texture temporary rather than evicting without an available slot.
                    false
                };
                if reserved {
                    shared.reserved_bytes += bytes;
                    pool.available
                        .budget
                        .as_ref()
                        .expect("Texture pool must have a budget")
                        .reserved_bytes
                        .fetch_add(bytes, Ordering::Relaxed);
                }
                Some((pool, reused, reserved))
            }
        };
        let Some((pool, reused, reserved)) = allocation else {
            return PoolEntry {
                item: Some(create_texture(descriptors, key)),
                description: AlwaysCompatible,
                pool: Weak::new(),
                reservation: None,
            };
        };
        let reservation = reserved.then(|| Reservation {
            pool: Arc::downgrade(&pool.available),
            bytes,
        });
        // GPU handles and retired pools are dropped only after all locks are released.
        drop(evicted);
        drop(retired);
        let item = if let Some((texture, _)) = reused {
            texture
        } else {
            // The reservation guard releases its charge if creation panics.
            (pool.constructor)(descriptors, &AlwaysCompatible)
        };
        PoolEntry {
            item: Some(item),
            description: AlwaysCompatible,
            pool: Arc::downgrade(&pool.available),
            reservation,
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
    budget: Option<PoolBudget<T>>,
}

impl<T> PoolInner<T> {
    // All budgeted operations acquire the shared budget before the pool lock.
    // Unbudgeted buffer pools use only the pool lock.
    fn with_available<R>(
        &self,
        f: impl FnOnce(&mut Vec<Idle<T>>, Option<(&mut TextureCacheBudget, &PoolBudget<T>)>) -> R,
    ) -> R {
        if let Some(budget) = &self.budget {
            let mut shared = budget.shared.lock().expect("Texture budget lock poisoned");
            let mut available = self.available.lock().expect("Pool lock poisoned");
            f(&mut available, Some((&mut shared, budget)))
        } else {
            let mut available = self.available.lock().expect("Pool lock poisoned");
            f(&mut available, None)
        }
    }

    fn advance_frame(&self) -> Vec<T> {
        let frame = self.frame.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.with_available(|available, mut budget| {
            let mut expired = Vec::new();
            let mut index = 0;
            while index < available.len() {
                if frame.wrapping_sub(available[index].returned_at) >= MAX_IDLE_FRAMES {
                    let item = available.swap_remove(index).item;
                    if let Some((shared, charge)) = budget.as_mut()
                        && let Some(bytes) = charge.bytes_for(&item)
                    {
                        shared.cached_bytes = shared.cached_bytes.checked_sub(bytes).expect("Pool charge underflow");
                    }
                    expired.push(item);
                } else {
                    index += 1;
                }
            }
            expired
        })
    }

    #[cfg(test)]
    fn evict_one_idle(&self) -> Option<T> {
        self.with_available(|available, budget| {
            let item = available.pop()?.item;
            if let Some((shared, charge)) = budget
                && let Some(bytes) = charge.bytes_for(&item)
            {
                shared.cached_bytes = shared
                    .cached_bytes
                    .checked_sub(bytes)
                    .expect("Pool charge underflow");
            }
            Some(item)
        })
    }
}

// A reservation promises space in the idle cache when a checked-out texture is
// returned. It is not a GPU allocation limit. Weak ownership preserves the pool's
// existing ability to disappear while entries remain borrowed.
struct Reservation<T> {
    pool: Weak<PoolInner<T>>,
    bytes: u64,
}

impl<T> Drop for Reservation<T> {
    fn drop(&mut self) {
        if self.bytes == 0 {
            return;
        }
        if let Some(pool) = self.pool.upgrade()
            && let Some(charge) = &pool.budget
            && let Ok(mut shared) = charge.shared.lock()
        {
            let held = charge.reserved_bytes.load(Ordering::Relaxed);
            if let (Some(total), Some(local)) = (
                shared.reserved_bytes.checked_sub(self.bytes),
                held.checked_sub(self.bytes),
            ) {
                shared.reserved_bytes = total;
                charge.reserved_bytes.store(local, Ordering::Relaxed);
            } else if !std::thread::panicking() {
                panic!("Pool reservation underflow");
            }
        }
    }
}

impl<T> Drop for PoolInner<T> {
    fn drop(&mut self) {
        if let Some(budget) = &self.budget {
            let Ok(mut shared) = budget.shared.lock() else {
                return;
            };
            let Ok(available) = self.available.get_mut() else {
                return;
            };
            let reserved = budget.reserved_bytes.load(Ordering::Relaxed);
            shared.reserved_bytes = shared
                .reserved_bytes
                .checked_sub(reserved)
                .expect("Pool reservation underflow");
            let bytes = available
                .iter()
                .filter_map(|idle| budget.bytes_for(&idle.item))
                .try_fold(0u64, u64::checked_add)
                .expect("Pool charge overflow");
            shared.cached_bytes = shared
                .cached_bytes
                .checked_sub(bytes)
                .expect("Pool charge underflow");
        }
    }
}

pub struct BufferPool<Type, Description: BufferDescription> {
    available: Arc<PoolInner<(Type, Description)>>,
    constructor: Constructor<Type, Description>,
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
                budget: None,
            }),
            constructor,
        }
    }

    fn new_budgeted(
        constructor: Constructor<Type, Description>,
        shared: Arc<Mutex<TextureCacheBudget>>,
        bytes_per_item: Option<u64>,
    ) -> Self {
        Self {
            available: Arc::new(PoolInner {
                available: Mutex::new(vec![]),
                frame: AtomicU64::new(0),
                budget: Some(PoolBudget {
                    shared,
                    reserved_bytes: AtomicU64::new(0),
                    bytes_per_item,
                    item_bytes: None,
                }),
            }),
            constructor,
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
        }
    }

    pub(crate) fn advance_frame(&self) {
        let mut expired = self.available.advance_frame();
        self.available.with_available(|available, budget| {
            if let Some((shared, charge)) = budget {
                let frame = self.available.frame.load(Ordering::Relaxed);
                while shared.cached_bytes > MAX_IDLE_READBACK_BYTES {
                    let Some((index, _)) = available.iter().enumerate()
                        .max_by_key(|(_, idle)| frame.wrapping_sub(idle.returned_at))
                    else { break };
                    let item = available.remove(index).item;
                    let bytes = charge.bytes_for(&item).expect("Cached buffer must have a known size");
                    shared.cached_bytes = shared.cached_bytes.checked_sub(bytes).expect("Pool charge underflow");
                    expired.push(item);
                }
            }
        });
        drop(expired);
    }

    pub(crate) fn memory_stats(&self) -> (u64, u64) {
        self.available.budget.as_ref().map_or((0, 0), |budget| {
            let shared = budget.shared.lock().expect("Buffer budget lock poisoned");
            (shared.cached_bytes, shared.reserved_bytes)
        })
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
        let (reused, reservation) = self.available.with_available(|available, budget| {
            let mut best: Option<(Description::Cost, usize)> = None;
            for (i, idle) in available.iter().enumerate() {
                let (_, candidate) = &idle.item;
                if let Some(cost) = description.cost_to_use(candidate) {
                    if best.as_ref().is_none_or(|(best_cost, _)| &cost < best_cost) {
                        best = Some((cost, i));
                    }
                }
            }
            let Some((_, index)) = best else {
                return (None, None);
            };
            let item = available.swap_remove(index).item;
            let reservation = if let Some((shared, charge)) = budget
                && let Some(bytes) = charge.bytes_for(&item)
            {
                shared.cached_bytes = shared
                    .cached_bytes
                    .checked_sub(bytes)
                    .expect("Pool charge underflow");
                if charge.item_bytes.is_some() {
                    shared.reserved_bytes += bytes;
                    charge.reserved_bytes.fetch_add(bytes, Ordering::Relaxed);
                    Some(Reservation {
                        pool: Arc::downgrade(&self.available),
                        bytes,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            (Some(item), reservation)
        });
        let (item, used_description, reservation) = if let Some((item, used_description)) = reused {
            (item, used_description, reservation)
        } else {
            // The actual size is known only after construction, which stays outside locks.
            let item = (construct(&description), description);
            let mut evicted = Vec::new();
            let reservation = self.available.with_available(|available, budget| {
                let Some((shared, charge)) = budget else {
                    return None;
                };
                if charge.item_bytes.is_none() {
                    return None;
                }
                let bytes = charge.bytes_for(&item)?;
                if bytes > shared.max_bytes - shared.reserved_bytes {
                    return None;
                }
                let target_cached = shared.max_bytes - shared.reserved_bytes - bytes;
                let frame = self.available.frame.load(Ordering::Relaxed);
                while shared.cached_bytes > target_cached {
                    let Some((index, _)) = available
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, idle)| frame.wrapping_sub(idle.returned_at))
                    else {
                        return None;
                    };
                    let old = available.remove(index).item;
                    let old_bytes = charge.bytes_for(&old).expect("Cached buffer must have a known size");
                    shared.cached_bytes = shared.cached_bytes.checked_sub(old_bytes).expect("Pool charge underflow");
                    evicted.push(old);
                }
                shared.reserved_bytes += bytes;
                charge.reserved_bytes.fetch_add(bytes, Ordering::Relaxed);
                Some(Reservation {
                    pool: Arc::downgrade(&self.available),
                    bytes,
                })
            });
            // Release GPU handles only after the budget and pool locks are released.
            drop(evicted);
            (item.0, item.1, reservation)
        };
        PoolEntry {
            item: Some(item),
            description: used_description,
            pool: Arc::downgrade(&self.available),
            reservation,
        }
    }
}

pub struct PoolEntry<Type, Description: BufferDescription> {
    item: Option<Type>,
    description: Description,
    pool: Weak<PoolInner<(Type, Description)>>,
    reservation: Option<Reservation<(Type, Description)>>,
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
        // A failed mapping may leave a buffer pending; do not recycle during unwind.
        if std::thread::panicking() {
            return;
        }

        if let Some(item) = self.item.take()
            && let Some(pool) = self.pool.upgrade()
        {
            let mut returned = Some((item, self.description.clone()));
            pool.with_available(|available, budget| {
                let cache = match budget {
                    Some((budget, charge)) => {
                        if let Some(reservation) = &mut self.reservation {
                            budget.reserved_bytes = budget
                                .reserved_bytes
                                .checked_sub(reservation.bytes)
                                .expect("Pool reservation underflow");
                            charge
                                .reserved_bytes
                                .fetch_sub(reservation.bytes, Ordering::Relaxed);
                            reservation.bytes = 0;
                        }
                        if let Some(bytes) =
                            charge.bytes_for(returned.as_ref().expect("Returned item exists"))
                            && bytes
                                <= budget.max_bytes - budget.cached_bytes - budget.reserved_bytes
                        {
                            budget.cached_bytes += bytes;
                            true
                        } else {
                            false
                        }
                    }
                    None => true,
                };
                if cache {
                    available.push(Idle {
                        item: returned.take().expect("Returned item exists"),
                        returned_at: pool.frame.load(Ordering::Relaxed),
                    });
                }
            });
            // A rejected resource is dropped only after both locks are released.
            drop(returned);
        }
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
    fn reservations_become_cache_entries_and_release_on_unwind() {
        let budget = budget(16);
        let pool = pool(&budget, Some(8));
        let reservation = make_reservation(&pool, 8);
        let entry = PoolEntry {
            item: Some(7),
            description: AlwaysCompatible,
            pool: Arc::downgrade(&pool.available),
            reservation: Some(reservation),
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
    fn readback_pool_caps_idle_bytes_and_expires_after_90_frames() {
        assert_eq!(MAX_CACHED_READBACK_BYTES, 32 * 1024 * 1024);
        assert_eq!(MAX_IDLE_READBACK_BYTES, 16 * 1024 * 1024);
        let pool = readback_pool();
        let first = pool.take_with(AlwaysCompatible, |_| 12 * 1024 * 1024);
        let second = pool.take_with(AlwaysCompatible, |_| 8 * 1024 * 1024);
        drop(first);
        pool.advance_frame();
        drop(second);
        assert_eq!(pool.cached_bytes(), 20 * 1024 * 1024);
        pool.advance_frame();
        assert_eq!(pool.cached_bytes(), 8 * 1024 * 1024);
        for _ in 0..(MAX_IDLE_FRAMES - 2) { pool.advance_frame(); }
        assert_eq!(pool.cached_bytes(), 8 * 1024 * 1024);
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
