use crate::DEFAULT_PLAYER_VERSION;
use crate::avm_rng::AvmRng;
use crate::avm1::Attribute;
use crate::avm1::Avm1;
use crate::avm1::Object;
use crate::avm1::Value;
use crate::avm1::{Activation, ActivationIdentifier};
use crate::avm2::object::EventObject as Avm2EventObject;
use crate::avm2::{
    Activation as Avm2Activation, Avm2, CallStack, OptimizerSettings, SharedObjectObject,
};
use crate::backend::navigator::ErrorResponse;
use crate::backend::navigator::FetchReason;
use crate::backend::navigator::OwnedFuture;
use crate::backend::navigator::SuccessResponse;
use crate::backend::ui::FontDefinition;
use crate::backend::{
    audio::{AudioBackend, AudioManager},
    locale::LocaleBackend,
    log::LogBackend,
    navigator::{NavigatorBackend, Request},
    storage::StorageBackend,
    ui::{MouseCursor, UiBackend},
};
use crate::compatibility_rules::CompatibilityRules;
use crate::compatibility_rules::UrlRewriteStage;
use crate::config::{Letterbox, NetworkingAccessMode};
use crate::context::{ActionQueue, ActionType, RenderContext, UpdateContext};
use crate::context_menu::{
    BuiltInItemFlags, ContextMenuCallback, ContextMenuItem, ContextMenuState,
};
use crate::display_object::Avm2MousePick;
use crate::display_object::{
    EditText, GotoInfo, InteractiveObject, Stage, StageAlign, StageDisplayState, StageScaleMode,
    StopOrPlay, TInteractiveObject, WindowMode,
};
use crate::events::GamepadButton;
use crate::events::PlayerNotification;
use crate::events::{ButtonKeyCode, ClipEvent, ClipEventResult, KeyCode, MouseButton, PlayerEvent};
use crate::external::{ExternalInterface, ExternalInterfaceProvider, NullFsCommandProvider};
use crate::external::{FsCommandProvider, Value as ExternalValue};
use crate::focus_tracker::NavigationDirection;
use crate::font::DefaultFont;
use crate::frame_lifecycle::{FramePhase, run_all_phases_avm2};
use crate::input::InputEvent;
use crate::input::InputManager;
use crate::library::Library;
use crate::limits::ExecutionLimit;
use crate::loader::{LoadBehavior, LoadManager};
use crate::local_connection::LocalConnections;
use crate::net_connection::NetConnections;
use crate::orphan_manager::OrphanManager;
use crate::prelude::*;
use crate::socket::Sockets;
use crate::streams::StreamManager;
use crate::string::{AvmString, AvmStringInterner, StringContext};
use crate::stub::StubCollection;
use crate::system_properties::SystemProperties;
use crate::tag_utils::{SwfMovie, SwfMovieData};
use crate::timer::Timers;
use crate::vminterface::Instantiator;
use async_channel::Sender;
use enumset::EnumSet;
use fnv::FnvHashSet;
use gc_arena::lock::GcRefLock;
use gc_arena::{Collect, DynamicRootSet, Mutation, Rootable};
use ruffle_common::duration::FloatDuration;
use ruffle_macros::istr;
use ruffle_render::backend::{RenderBackend, ViewportDimensions, null::NullRenderer};
use ruffle_render::commands::CommandList;
use ruffle_render::quality::StageQuality;
use ruffle_render::transform::TransformStack;
use ruffle_video::backend::VideoBackend;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::rc::{Rc, Weak as RcWeak};
use std::str::FromStr;
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tracing::instrument;
use web_time::Instant;

#[cfg(feature = "default_font")]
pub const FALLBACK_DEVICE_FONT: &[u8] = include_bytes!("../assets/notosans.subset.ttf.gz");

#[derive(Collect)]
#[collect(no_drop)]
struct GcRoot<'gc> {
    avm2_callstack: GcRefLock<'gc, CallStack<'gc>>,
    data: GcRefLock<'gc, GcRootData<'gc>>,
}

#[derive(Clone)]
pub struct StaticCallstack {
    arena: RcWeak<RefCell<GcArena>>,
}

impl StaticCallstack {
    pub fn avm2(&self, f: impl for<'gc> FnOnce(&CallStack<'gc>)) {
        if let Some(arena) = self.arena.upgrade()
            && let Ok(arena) = arena.try_borrow()
        {
            arena.mutate(|_, root| {
                let callstack = root.avm2_callstack.borrow();
                if !callstack.is_empty() {
                    f(&callstack);
                }
            })
        }
    }
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct MouseData<'gc> {
    /// A set of custom cursors registered via `flash.ui.Mouse.registerCursor()`.
    pub custom_cursors: FnvHashSet<AvmString<'gc>>,

    /// When setting `flash.ui.Mouse.cursor`, if the value exists
    /// in `custom_cursors`, then it will be stored here for the
    /// getter to return, but `forced_cursor` will still be `None`.
    pub current_custom_cursor: Option<AvmString<'gc>>,

    /// The object that the mouse is currently hovering over.
    pub hovered: Option<InteractiveObject<'gc>>,

    /// If the mouse is down, the object that the mouse is currently pressing.
    pub pressed: Option<InteractiveObject<'gc>>,
    pub right_pressed: Option<InteractiveObject<'gc>>,
    pub middle_pressed: Option<InteractiveObject<'gc>>,

    /// The cursor forced through `flash.ui.Mouse.cursor`. `None` corresponds to
    /// `MouseCursor.AUTO`: the cursor is chosen automatically from the object
    /// under the pointer. Any other value overrides that automatic choice.
    #[collect(require_static)]
    pub forced_cursor: Option<MouseCursor>,

    /// Whether `Player::update_drag` is currently inside its drop-target
    /// mouse pick.
    ///
    /// That pick resolves AVM1 `hitArea` properties, which can run a user
    /// getter that calls `stopDrag()` and thereby re-enter `update_drag`
    /// while the drag is still active; this flag makes the nested call a
    /// no-op instead of recursing until stack overflow.
    pub updating_drop_target: bool,
}

impl<'gc> MouseData<'gc> {
    pub fn pressed(&self, button: MouseButton) -> Option<InteractiveObject<'gc>> {
        match button {
            MouseButton::Unknown => None,
            MouseButton::Left => self.pressed,
            MouseButton::Right => self.right_pressed,
            MouseButton::Middle => self.middle_pressed,
        }
    }

    pub fn set_pressed(&mut self, button: MouseButton, value: Option<InteractiveObject<'gc>>) {
        match button {
            MouseButton::Unknown => {}
            MouseButton::Left => self.pressed = value,
            MouseButton::Right => self.right_pressed = value,
            MouseButton::Middle => self.middle_pressed = value,
        }
    }
}

#[derive(Collect)]
#[collect(no_drop)]
struct GcRootData<'gc> {
    root_swf: SwfMovie<'gc>,

    library: Library<'gc>,

    /// The root of the display object hierarchy.
    ///
    /// It's children are the `level`s of AVM1, it may also be directly
    /// accessed in AVM2.
    stage: Stage<'gc>,

    mouse_data: MouseData<'gc>,

    /// The object being dragged via a `startDrag` action.
    drag_object: Option<DragObject<'gc>>,

    /// Interpreter state for AVM1 code.
    avm1: Avm1<'gc>,

    /// Interpreter state for AVM2 code.
    avm2: Avm2<'gc>,

    action_queue: ActionQueue<'gc>,
    interner: AvmStringInterner<'gc>,

    /// Object which manages asynchronous processes that need to interact with
    /// data in the GC arena.
    load_manager: LoadManager<'gc>,

    avm1_shared_objects: HashMap<String, Object<'gc>>,

    avm2_shared_objects: HashMap<String, SharedObjectObject<'gc>>,

    /// Text fields with unbound variable bindings.
    unbound_text_fields: Vec<EditText<'gc>>,

    /// Timed callbacks created with `setInterval`/`setTimeout`.
    timers: Timers<'gc>,

    current_context_menu: Option<ContextMenuState<'gc>>,

    /// External interface for (for example) JavaScript <-> ActionScript interaction
    external_interface: ExternalInterface<'gc>,

    /// Manager of active sound instances.
    audio_manager: AudioManager<'gc>,

    /// List of actively playing streams to decode.
    stream_manager: StreamManager<'gc>,

    sockets: Sockets<'gc>,

    /// List of active NetConnection objects.
    net_connections: NetConnections<'gc>,

    local_connections: LocalConnections<'gc>,

    orphan_manager: OrphanManager<'gc>,

    /// Dynamic root for allowing handles to GC objects to exist outside of the GC.
    dynamic_root: DynamicRootSet<'gc>,

    post_frame_callbacks: Vec<PostFrameCallback<'gc>>,

    /// Weak handles of `cacheAsBitmap` objects, rotated by cold eviction.
    bitmap_cache_registry: VecDeque<gc_arena::GcWeak<'gc, crate::display_object::DisplayObjectBase<'gc>>>,
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct PostFrameCallback<'gc> {
    #[collect(require_static)]
    #[expect(clippy::type_complexity)]
    pub callback: Box<dyn for<'b> FnOnce(&mut UpdateContext<'b>, DisplayObject<'b>) + 'static>,
    pub data: DisplayObject<'gc>,
}

impl<'gc> GcRootData<'gc> {
    /// Splits out parameters for creating an `UpdateContext`
    /// (because we can borrow fields of `self` independently)
    #[expect(clippy::type_complexity)]
    fn update_context_params(
        &mut self,
    ) -> (
        Stage<'gc>,
        &mut SwfMovie<'gc>,
        &mut Library<'gc>,
        &mut ActionQueue<'gc>,
        &mut AvmStringInterner<'gc>,
        &mut Avm1<'gc>,
        &mut Avm2<'gc>,
        &mut Option<DragObject<'gc>>,
        &mut LoadManager<'gc>,
        &mut HashMap<String, Object<'gc>>,
        &mut HashMap<String, SharedObjectObject<'gc>>,
        &mut Vec<EditText<'gc>>,
        &mut Timers<'gc>,
        &mut Option<ContextMenuState<'gc>>,
        &mut ExternalInterface<'gc>,
        &mut AudioManager<'gc>,
        &mut StreamManager<'gc>,
        &mut Sockets<'gc>,
        &mut NetConnections<'gc>,
        &mut LocalConnections<'gc>,
        &mut OrphanManager<'gc>,
        &mut Vec<PostFrameCallback<'gc>>,
        &mut MouseData<'gc>,
        DynamicRootSet<'gc>,
    ) {
        (
            self.stage,
            &mut self.root_swf,
            &mut self.library,
            &mut self.action_queue,
            &mut self.interner,
            &mut self.avm1,
            &mut self.avm2,
            &mut self.drag_object,
            &mut self.load_manager,
            &mut self.avm1_shared_objects,
            &mut self.avm2_shared_objects,
            &mut self.unbound_text_fields,
            &mut self.timers,
            &mut self.current_context_menu,
            &mut self.external_interface,
            &mut self.audio_manager,
            &mut self.stream_manager,
            &mut self.sockets,
            &mut self.net_connections,
            &mut self.local_connections,
            &mut self.orphan_manager,
            &mut self.post_frame_callbacks,
            &mut self.mouse_data,
            self.dynamic_root,
        )
    }
}

type GcArena = gc_arena::Arena<Rootable![GcRoot<'_>]>;

/// Pay at most a bounded amount of GC debt per player update. A completed
/// cycle has processed the pre-existing heap, so its deferred debt is cleared.
fn collect_gc_step<R>(arena: &mut gc_arena::Arena<R>, max_debt: f64) -> (bool, bool)
where
    R: for<'gc> gc_arena::Rootable<'gc>,
    for<'gc> gc_arena::arena::Root<'gc, R>: Collect<'gc>,
{
    let metrics = arena.metrics().clone();
    let heap_objects = metrics.total_gc_count().max(1) as f64;
    metrics.set_pacing(gc_arena::metrics::Pacing {
        sleep_factor: (50_000.0 / heap_objects).min(0.2),
        ..Default::default()
    });
    let was_active = arena.collection_phase() != gc_arena::arena::CollectionPhase::Sleeping;
    let debt = metrics.allocation_debt();
    let before_phase = arena.collection_phase();
    let before_objects = metrics.total_gc_count();
    if debt <= 0.0 && !(before_objects == 0 && before_phase == gc_arena::arena::CollectionPhase::Sweeping) {
        return (false, false);
    }
    let deferred = (debt - max_debt).max(0.0);
    metrics.adjust_debt(-deferred);
    arena.cycle_debt();
    // gc-arena reports zero debt as soon as the final allocation is freed,
    // even if its empty sweep list has not yet transitioned to Sleeping.
    if metrics.total_gc_count() == 0
        && arena.collection_phase() == gc_arena::arena::CollectionPhase::Sweeping
    {
        arena.finish_cycle();
    }
    let finished = (was_active || debt > 0.0)
        && arena.collection_phase() == gc_arena::arena::CollectionPhase::Sleeping;
    if !finished {
        metrics.adjust_debt(deferred);
    }
    let progressed = finished || arena.collection_phase() != before_phase
        || metrics.total_gc_count() != before_objects || metrics.allocation_debt() != debt;
    (finished, progressed)
}

/// Bound how much GC debt a single incremental step may repay.
///
/// The historical fixed amount (512 * multiplier) cannot keep up once a large
/// heap defers millions of units of debt: each step did work, but the debt grew
/// faster, so cycles slowed down exactly when they were needed most. Raise the
/// per-step repayment for a real backlog (or sustained pressure); the wall-clock
/// budget in `MaintenanceBudget::can_gc` and the 64-step cap still bound the
/// total work per update.
fn gc_step_debt_limit(pressure: GcPressure, debt: f64) -> f64 {
    let base = 512.0 * pressure.multiplier();
    if debt > 32_768.0 || matches!(pressure, GcPressure::Medium | GcPressure::High) {
        base.max((debt / 16.0).min(16_384.0))
    } else {
        base
    }
}

// Retain the original deterministic pacing test's 8,000-unit step.
#[cfg(test)]
fn collect_gc_incrementally<R>(arena: &mut gc_arena::Arena<R>) -> bool
where
    R: for<'gc> gc_arena::Rootable<'gc>,
    for<'gc> gc_arena::arena::Root<'gc, R>: Collect<'gc>,
{
    collect_gc_step(arena, 8_000.0).0
}


/// Timings accumulated during ticks until the next render. Categories can overlap.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct SlowFrameBreakdown {
    ticks: u64,
    preload_us: u64,
    avm2_us: u64,
    run_actions_us: u64,
    drag_pick_us: u64,
    gc_us: u64,
    gc_steps: u64,
    maint_us: u64,
    socket_us: u64,
    net_conn_us: u64,
    worker_us: u64,
    timer_us: u64,
    stream_us: u64,
    audio_us: u64,
}

fn elapsed_us(start: Instant) -> u64 {
    start.elapsed().as_micros().min(u64::MAX as u128) as u64
}

fn next_profile_window(counter: &mut u64, window: u64) -> bool {
    *counter += 1;
    if *counter >= window {
        *counter = 0;
        true
    } else {
        false
    }
}

struct MemoryMib(Option<u64>);

impl fmt::Display for MemoryMib {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(bytes) => write!(f, "{:.1}", bytes as f64 / (1024.0 * 1024.0)),
            None => f.write_str("unavailable"),
        }
    }
}

struct MemoryBytes(Option<u64>);

impl fmt::Display for MemoryBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(bytes) => write!(f, "{bytes}"),
            None => f.write_str("unavailable"),
        }
    }
}

/// One-line GPU residency summary emitted next to `Memory stats:`.
struct GpuLiveLine(ruffle_render::backend::GpuLiveBreakdown);

impl fmt::Display for GpuLiveLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let gpu = &self.0;
        let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
        let total_log = gpu.bmp_logical_bytes
            + gpu.empty_logical_bytes
            + gpu.pool_logical_bytes
            + gpu.pb_tex_bytes
            + gpu.mesh_buf_bytes
            + gpu.other_buf_bytes;
        let total_al = gpu.bmp_aligned_bytes
            + gpu.empty_aligned_bytes
            + gpu.pool_aligned_bytes
            + gpu.pb_tex_bytes
            + gpu.mesh_buf_bytes
            + gpu.other_buf_bytes;
        write!(f,
            "GPU live: bmp={}(log={:.1}MiB/64k={:.1}MiB) empty={}(log={:.1}MiB/64k={:.1}MiB) pool={}(log={:.1}MiB/al={:.1}MiB) pb_tex={}({:.1}MiB) mesh_buf={}({:.1}MiB) other_buf={}({:.1}MiB) total_log={:.1}MiB total_al={:.1}MiB pool_idle_mib={:.1} pool_active_mib={:.1} deferred_tex_count={} deferred_tex_mib={:.1} deferred_buf_count={} deferred_buf_mib={:.1} empty_pool={}({:.1}MiB)",
            gpu.bmp_count, mib(gpu.bmp_logical_bytes), mib(gpu.bmp_aligned_bytes),
            gpu.empty_count, mib(gpu.empty_logical_bytes), mib(gpu.empty_aligned_bytes),
            gpu.pool_count, mib(gpu.pool_logical_bytes), mib(gpu.pool_aligned_bytes),
            gpu.pb_tex_count, mib(gpu.pb_tex_bytes),
            gpu.mesh_buf_count, mib(gpu.mesh_buf_bytes),
            gpu.other_buf_count, mib(gpu.other_buf_bytes),
            mib(total_log), mib(total_al),
            mib(gpu.pool_idle_bytes), mib(gpu.pool_active_bytes),
            gpu.deferred_texture_count, mib(gpu.deferred_texture_bytes),
            gpu.deferred_buffer_count, mib(gpu.deferred_buffer_bytes),
            gpu.empty_pooled_count, mib(gpu.empty_pooled_bytes))
    }
}

struct MemoryLedger {
    movies: usize,
    audio_sounds: Option<usize>,
    gc_objects: usize,
    gc_cycles: u64,
    gc_debt: u64,
    movies_swept: u64,
    sounds_unloaded: u64,
    process: Option<crate::backend::ui::ProcessMemoryStats>,
    swf_bytes: u64,
    bitmap_cpu_bytes: u64,
    render: Option<ruffle_render::backend::RenderMemoryStats>,
    audio_bytes: Option<u64>,
    evicted_shapes: u64,
    evicted_bitmaps: u64,
    evicted_bitmap_caches: u64,
    evicted_cpu_bitmaps: u64,
    rejects: crate::library::EvictionRejectStats,
    shape_cpu_bytes: u64,
}

impl fmt::Display for MemoryLedger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let process = self.process;
        let stats = self.render;
        let rejects = self.rejects;
        write!(f,
            "Memory stats: movies={} audio_sounds={:?} gc_objects={} gc_cycles={} gc_debt={} movies_swept={} sounds_unloaded={} proc_private_mib={} proc_ws_mib={} gc_total_kib=unavailable swf_bytes={} bitmap_cpu_bytes={} active_bitmap_bytes={} active_shape_bytes={} audio_bytes={} evicted_shapes={} evicted_bitmaps={} pool_cached_mib={} pool_reserved_mib={} pool_active_mib={} readback_cached_mib={} readback_reserved_mib={} readback_mib={} rust_heap_mib={} rust_heap_peak_mib={} evict_rej_cool={} evict_rej_shape={} evict_rej_shared={} evict_rej_unloaded={} evict_scans={} pool_active_unknown_items={} shape_cpu_bytes={} evicted_cpu_bitmaps={} evicted_caches={}",
            self.movies, self.audio_sounds, self.gc_objects, self.gc_cycles, self.gc_debt,
            self.movies_swept, self.sounds_unloaded,
            MemoryMib(process.map(|s| s.private_bytes)), MemoryMib(process.map(|s| s.working_set_bytes)),
            self.swf_bytes, self.bitmap_cpu_bytes,
            MemoryBytes(stats.and_then(|s| s.active_bitmap_bytes)), MemoryBytes(stats.and_then(|s| s.active_shape_bytes)),
            MemoryBytes(self.audio_bytes), self.evicted_shapes, self.evicted_bitmaps,
            MemoryMib(stats.map(|s| s.texture_cached_bytes)), MemoryMib(stats.map(|s| s.texture_reserved_bytes)),
            MemoryMib(stats.and_then(|s| s.pool_active_bytes)),
            MemoryMib(stats.map(|s| s.readback_cached_bytes)), MemoryMib(stats.map(|s| s.readback_reserved_bytes)),
            MemoryMib(stats.and_then(|s| s.readback_active_bytes)),
            MemoryMib(process.and_then(|s| s.rust_heap_live_bytes)), MemoryMib(process.and_then(|s| s.rust_heap_peak_bytes)),
            rejects.cooldown, rejects.shape_fill, rejects.shared_handle, rejects.unloaded, rejects.scans,
            MemoryBytes(stats.map(|s| s.pool_active_unknown_items)),
            self.shape_cpu_bytes,
            self.evicted_cpu_bitmaps,
            self.evicted_bitmap_caches,
        )
    }
}

/// Size-class labels matching `desktop`'s `TrackingAllocator` bucket order.
const HEAP_BUCKET_LABELS: [&str; 16] = [
    "<=16B", "32B", "64B", "128B", "256B", "512B", "1K", "2K", "4K", "8K", "16K", "32K", "64K",
    "128K", "256K", ">256K",
];

/// One extra log line listing the largest live Rust heap size buckets.
struct HeapSizeBuckets([u64; 16]);

impl fmt::Display for HeapSizeBuckets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total: u64 = self.0.iter().copied().sum();
        f.write_str("Heap size buckets:")?;
        if total == 0 {
            return f.write_str(" unavailable");
        }
        let mut order: Vec<usize> = (0..self.0.len()).filter(|index| self.0[*index] > 0).collect();
        order.sort_by_key(|index| std::cmp::Reverse(self.0[*index]));
        order.truncate(8);
        for index in order {
            let bytes = self.0[index];
            let mib = bytes as f64 / (1024.0 * 1024.0);
            let percent = bytes as f64 * 100.0 / total as f64;
            write!(f, " {}={mib:.2}MiB({percent:.1}%)", HEAP_BUCKET_LABELS[index])?;
        }
        write!(f, " total={:.2}MiB", total as f64 / (1024.0 * 1024.0))
    }
}

/// One extra log line describing the process virtual memory split, so memory
/// that never appears in the Rust allocation counters can still be attributed.
struct PrivateVmLine(crate::backend::ui::PrivateVmBreakdown);

impl fmt::Display for PrivateVmLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let vm = self.0;
        let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
        write!(
            f,
            "Private VM breakdown: priv={:.1}MiB(regs={}) mapped={:.1}MiB img={:.1}MiB [<1M={:.1} 1-16M={:.1} 16-64M={:.1} >=64M={:.1} top={:.1}MiB] large_regs={} huge_regs={} top8=[{}]",
            mib(vm.private_commit_bytes),
            vm.private_region_count,
            mib(vm.mapped_commit_bytes),
            mib(vm.image_commit_bytes),
            mib(vm.small_private_bytes),
            mib(vm.mid_private_bytes),
            mib(vm.large_private_bytes),
            mib(vm.huge_private_bytes),
            mib(vm.top_private_region_bytes),
            vm.large_private_region_count,
            vm.huge_private_region_count,
            vm.top_private_regions_mib
                .iter()
                .map(|region| region.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    }
}

const DIAGNOSTIC_WINDOW: usize = 300;
const DIAGNOSTIC_STAGES: [&str; 7] = [
    "avm2_frame", "gc_step", "weak_sweep", "library_sweep",
    "render_record", "wgpu_submit", "render_total",
];
static NEXT_PLAYER_ID: AtomicU64 = AtomicU64::new(1);

struct DiagnosticWindow {
    samples: [f64; DIAGNOSTIC_WINDOW],
    next: usize,
    len: usize,
    discarded: u64,
}

impl Default for DiagnosticWindow {
    fn default() -> Self {
        Self { samples: [0.0; DIAGNOSTIC_WINDOW], next: 0, len: 0, discarded: 0 }
    }
}

impl DiagnosticWindow {
    fn record(&mut self, player_id: u64, stage: &str, value: f64) -> Option<String> {
        if !value.is_finite() || value < 0.0 {
            self.discarded = self.discarded.saturating_add(1);
            return None;
        }
        self.samples[self.next] = value;
        self.next = (self.next + 1) % DIAGNOSTIC_WINDOW;
        self.len += 1;
        if self.len < DIAGNOSTIC_WINDOW { return None; }
        let mut sorted = self.samples;
        sorted.sort_unstable_by(f64::total_cmp);
        let n = self.len;
        let max = sorted[n - 1];
        let mean = (sorted.iter().sum::<f64>() / n as f64).min(max);
        let p95 = sorted[(n * 95).div_ceil(100) - 1];
        let p99 = sorted[(n * 99).div_ceil(100) - 1];
        let line = format!("frame diagnostics: CPU player_id={} stage=\"{}\" n={} mean_ms={:.3} p95_ms={:.3} max_ms={:.3} discarded={} p99_ms={:.3}",
            player_id, stage, n, mean, p95, max, self.discarded, p99);
        self.len = 0;
        self.discarded = 0;
        Some(line)
    }
}

struct FrameDiagnostics {
    player_id: u64,
    windows: [DiagnosticWindow; 7],
}

impl FrameDiagnostics {
    fn new() -> Self {
        Self { player_id: NEXT_PLAYER_ID.fetch_add(1, Ordering::Relaxed), windows: std::array::from_fn(|_| DiagnosticWindow::default()) }
    }
    fn record(&mut self, stage: usize, duration: Duration) {
        if let Some(line) = self.windows[stage].record(self.player_id, DIAGNOSTIC_STAGES[stage], duration.as_secs_f64() * 1000.0) {
            tracing::info!("{}", line);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GcPressure { #[default] Normal, Medium, High }

impl GcPressure {
    fn update(self, objects: usize, private_bytes: Option<u64>) -> Self {
        let bytes = private_bytes.unwrap_or(0);
        if objects >= 1_000_000 || bytes >= 1024 * 1024 * 1024
            || (self == Self::High && (objects >= 800_000 || bytes >= 800 * 1024 * 1024)) {
            Self::High
        } else if objects >= 500_000 || bytes >= 512 * 1024 * 1024
            || (self != Self::Normal && (objects >= 400_000 || bytes >= 400 * 1024 * 1024)) {
            Self::Medium
        } else { Self::Normal }
    }
    fn multiplier(self) -> f64 {
        match self { Self::Normal => 1.0, Self::Medium => 2.0, Self::High => 4.0 }
    }
}

#[cfg(test)]
mod gc_debt_limit_tests {
    use super::{gc_step_debt_limit, GcPressure};

    #[test]
    fn gc_step_debt_limit_adapts_to_pressure_and_debt() {
        // Normal pressure with a small debt keeps the historic base rate.
        assert_eq!(gc_step_debt_limit(GcPressure::Normal, 1_024.0), 512.0);
        // A real backlog raises per-step repayment even on Normal pressure.
        assert_eq!(gc_step_debt_limit(GcPressure::Normal, 65_536.0), 4_096.0);
        // Sustained pressure always gets at least its multiplier back.
        assert_eq!(gc_step_debt_limit(GcPressure::Medium, 512.0), 1_024.0);
        assert_eq!(gc_step_debt_limit(GcPressure::High, 1_024.0), 2_048.0);
        // The rising rate is capped so one step cannot monopolise a frame.
        assert_eq!(gc_step_debt_limit(GcPressure::High, 1_000_000.0), 16_384.0);
        assert_eq!(gc_step_debt_limit(GcPressure::Normal, 1_000_000.0), 16_384.0);
    }

    #[test]
    fn sample_gc_pressure_uses_only_the_lightweight_memory_probe() {
        let source = include_str!("player.rs");
        // Anchor on the real definition (a newline plus its signature); the
        // needle written in this test contains a literal backslash-n and cannot
        // match itself.
        let body = source
            .split("\n    fn sample_gc_pressure(&mut self) {")
            .nth(1)
            .and_then(|rest| rest.split("\n    fn ").next())
            .expect("sample_gc_pressure body");
        assert!(body.contains("process_memory_bytes"), "{body}");
        assert!(!body.contains("process_memory_stats"), "{body}");
    }
}

struct MaintenanceBudget {
    cycle_start: Instant,
    in_tick: bool,
    gc_used: Duration,
    maintenance_used: Duration,
    gc_steps: u32,
    gc_limit: Duration,
}

impl MaintenanceBudget {
    fn new(gc_limit: Duration) -> Self {
        Self { cycle_start: Instant::now(), in_tick: false, gc_used: Duration::ZERO,
            maintenance_used: Duration::ZERO, gc_steps: 0, gc_limit }
    }
    fn reset(&mut self) {
        self.cycle_start = Instant::now();
        self.gc_used = Duration::ZERO;
        self.maintenance_used = Duration::ZERO;
        self.gc_steps = 0;
    }
    fn begin_tick(&mut self) { self.reset(); self.in_tick = true; }
    fn end_tick(&mut self) { self.in_tick = false; }
    fn refresh_idle(&mut self) {
        if !self.in_tick && self.cycle_start.elapsed() >= Duration::from_millis(100) { self.reset(); }
    }
    fn can_gc(&self) -> bool { self.gc_used < self.gc_limit && self.gc_steps < 64 }
    fn can_maintain(&self) -> bool { self.maintenance_used < Duration::from_millis(1) }
}

#[cfg(not(target_family = "wasm"))]
fn player_env(name: &str) -> Option<String> { std::env::var(name).ok() }
#[cfg(target_family = "wasm")]
fn player_env(_name: &str) -> Option<String> { None }

fn gc_budget_from_env() -> Duration {
    let ms = player_env("MOLEHERO_GC_BUDGET_MS").and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && (0.5..=10.0).contains(v)).unwrap_or(2.0);
    Duration::from_secs_f64(ms / 1000.0)
}

fn positive_u64_env(name: &str, default: u64) -> u64 {
    player_env(name).and_then(|s| s.parse::<u64>().ok()).filter(|v| *v > 0).unwrap_or(default)
}

/// Conservative cold window for cacheAsBitmap textures, independent of the
/// window used for shapes/bitmaps. Shrinking it to 600 frames (20s) under
/// pressure caused eviction pulses and rebuild churn roughly every 20
/// seconds, so the normal window is doubled and the pressure window is never
/// shortened below the base window. A base of 0 disables cold release.
fn cold_bitmap_cache_frames(base_cold_frames: u64, under_pressure: bool) -> u64 {
    if base_cold_frames == 0 {
        0
    } else if under_pressure {
        base_cold_frames
    } else {
        base_cold_frames.saturating_mul(2)
    }
}

#[cfg(test)]
mod cold_bitmap_cache_frames_tests {
    use super::cold_bitmap_cache_frames;

    #[test]
    fn bitmap_cache_cold_window_is_conservative() {
        assert_eq!(cold_bitmap_cache_frames(1800, false), 3600);
        assert_eq!(cold_bitmap_cache_frames(1800, true), 1800);
        assert_eq!(cold_bitmap_cache_frames(0, true), 0);
        assert_eq!(cold_bitmap_cache_frames(0, false), 0);
    }
}

#[cfg(test)]
mod gc_pacing_tests {
    use super::{collect_gc_incrementally, next_profile_window, DiagnosticWindow, FloatDuration, GcPressure, MemoryLedger, PlayerBuilder, RunState, SlowFrameBreakdown};
    use crate::backend::ui::{PrivateVmBreakdown, ProcessMemoryStats};
    use crate::library::EvictionRejectStats;
    use ruffle_render::backend::RenderMemoryStats;
    use std::collections::HashMap;
    use gc_arena::{Arena, Gc, Rootable, Static};
    use std::rc::Rc;
    use std::time::Duration;

    #[test]
    fn pressure_has_hysteresis_for_objects_and_process_memory() {
        let mut pressure = GcPressure::Normal;
        pressure = pressure.update(500_000, None);
        assert_eq!(pressure, GcPressure::Medium);
        pressure = pressure.update(450_000, None);
        assert_eq!(pressure, GcPressure::Medium);
        pressure = pressure.update(1_000_000, None);
        assert_eq!(pressure, GcPressure::High);
        pressure = pressure.update(850_000, None);
        assert_eq!(pressure, GcPressure::High);
        pressure = pressure.update(450_000, None);
        assert_eq!(pressure, GcPressure::Medium);
        pressure = pressure.update(1, None);
        assert_eq!(pressure, GcPressure::Normal);
        assert_eq!(pressure.update(1, Some(1024 * 1024 * 1024)), GcPressure::High);
    }

    #[test]
    fn multiple_updates_share_the_tick_gc_budget() {
        let player = PlayerBuilder::new().build();
        let mut player = player.lock().unwrap();
        player.maintenance.begin_tick();
        player.maintenance.gc_limit = Duration::from_millis(2);
        player.maintenance.gc_used = Duration::from_millis(2);
        player.maintenance.gc_steps = 7;
        player.update(|_| ());
        player.update(|_| ());
        assert_eq!(player.maintenance.gc_steps, 7);
        assert_eq!(player.maintenance.gc_used, Duration::from_millis(2));
        player.maintenance.begin_tick();
        assert!(player.maintenance.can_gc());
        assert_eq!(player.maintenance.gc_steps, 0);
        player.maintenance.end_tick();
    }

    #[test]
    fn background_memory_mode_injects_debt_repaid_by_incremental_gc_and_tick_advances() {
        let player = PlayerBuilder::new().build();
        let mut player = player.lock().unwrap();
        player.set_background_memory_mode(true);
        assert!(player.background_memory_mode());
        let debt_before = player.gc_arena.borrow().metrics().allocation_debt();
        assert!(debt_before > 0.0, "gentle GC debt should be injected");
        // Idempotent: re-setting the same mode is a no-op.
        player.set_background_memory_mode(true);
        assert!(player.background_memory_mode());
        // The normal tick path keeps advancing frame by frame (no 0-FPS
        // special tick) and the existing budgeted incremental GC repays
        // the injected debt across those frames.
        player.run_state = RunState::Playing;
        let mut progressed = false;
        for _ in 0..300 {
            player.tick(FloatDuration::from_millis(34.0));
            assert!(!player.maintenance.in_tick);
            let debt_now = player.gc_arena.borrow().metrics().allocation_debt();
            if player.gc_cycles > 0 || debt_now < debt_before {
                progressed = true;
                break;
            }
        }
        assert!(progressed, "incremental GC should repay injected debt on tick frames");
        player.set_background_memory_mode(false);
        assert!(!player.background_memory_mode());
        player.set_background_memory_mode(false);
        assert!(!player.background_memory_mode());
    }
    #[test]
    fn tick_timings_accumulate_until_render() {
        let player = PlayerBuilder::new().build();
        let mut player = player.lock().unwrap();
        player.accumulate_tick_timing(Duration::from_millis(7), 1);
        player.accumulate_tick_timing(Duration::from_millis(11), 2);
        assert_eq!(player.frame_update_elapsed, Duration::from_millis(18));
        assert_eq!(player.frame_update_count, 3);
    }

    #[test]
    fn slow_frame_breakdown_accumulates_and_resets_at_render() {
        let player = PlayerBuilder::new().build();
        let mut player = player.lock().unwrap();
        player.accumulate_tick_timing(Duration::from_millis(7), 1);
        player.frame_breakdown.preload_us += 1200;
        player.frame_breakdown.gc_us += 700;
        player.frame_breakdown.gc_steps += 1;
        player.accumulate_tick_timing(Duration::from_millis(11), 0);
        player.frame_breakdown.preload_us += 300;
        player.frame_breakdown.gc_us += 400;
        player.frame_breakdown.gc_steps += 1;
        assert_eq!(player.frame_breakdown.ticks, 2);
        assert_eq!(player.frame_breakdown.preload_us, 1500);
        assert_eq!(player.frame_breakdown.gc_us, 1100);
        assert_eq!(player.frame_breakdown.gc_steps, 2);
        player.render_no_draw();
        assert_eq!(player.frame_breakdown, SlowFrameBreakdown::default());
        assert_eq!(player.frame_update_elapsed, Duration::ZERO);
        assert_eq!(player.frame_update_count, 0);
        assert_eq!(player.render_sequence, 1);
    }

    #[test]
    fn memory_ledger_formats_present_and_missing_fields() {
        let mut ledger = MemoryLedger {
            movies: 2, audio_sounds: Some(3), gc_objects: 4, gc_cycles: 5,
            gc_debt: 17, movies_swept: 6, sounds_unloaded: 7,
            process: Some(ProcessMemoryStats {
                private_bytes: 2 * 1024 * 1024,
                working_set_bytes: 3 * 1024 * 1024,
                rust_heap_live_bytes: Some(1536 * 1024),
                rust_heap_peak_bytes: None,
                rust_heap_size_buckets: None,
                private_vm_breakdown: None,
            }),
            swf_bytes: 8, bitmap_cpu_bytes: 9,
            render: Some(RenderMemoryStats {
                pool_active_bytes: Some(4 * 1024 * 1024),
                readback_active_bytes: Some(512 * 1024),
                pool_active_unknown_items: 3,
                ..Default::default()
            }),
            audio_bytes: None, evicted_shapes: 10, evicted_bitmaps: 11,
            evicted_bitmap_caches: 17, evicted_cpu_bitmaps: 16,
            rejects: EvictionRejectStats { cooldown: 12, shape_fill: 13, shared_handle: 14, ..Default::default() },
            shape_cpu_bytes: 15,
        };
        let line = ledger.to_string();
        let fields: HashMap<_, _> = line.split_whitespace().filter_map(|part| part.split_once('=')).collect();
        for (key, value) in [
            ("proc_private_mib", "2.0"), ("proc_ws_mib", "3.0"),
            ("rust_heap_mib", "1.5"), ("rust_heap_peak_mib", "unavailable"),
            ("pool_active_mib", "4.0"), ("readback_mib", "0.5"),
            ("pool_active_unknown_items", "3"), ("audio_bytes", "unavailable"),
            ("gc_total_kib", "unavailable"), ("gc_debt", "17"), ("evict_rej_cool", "12"),
            ("evict_rej_shape", "13"), ("evict_rej_shared", "14"),
            ("shape_cpu_bytes", "15"), ("evicted_cpu_bitmaps", "16"), ("evicted_caches", "17"),
        ] {
            assert_eq!(fields.get(key), Some(&value), "{key}");
        }
        ledger.render = None;
        ledger.process = None;
        let missing = ledger.to_string();
        let fields: HashMap<_, _> = missing.split_whitespace().filter_map(|part| part.split_once('=')).collect();
        for key in ["pool_active_mib", "readback_mib", "rust_heap_mib", "proc_private_mib", "pool_active_unknown_items"] {
            assert_eq!(fields.get(key), Some(&"unavailable"), "{key}");
        }
    }

    #[test]
    fn heap_size_buckets_display_lists_largest_buckets_first() {
        let mut buckets = [0u64; 16];
        buckets[1] = 1024 * 1024; // 32B
        buckets[9] = 4 * 1024 * 1024; // 8K
        buckets[15] = 3 * 1024 * 1024; // >256K
        let line = super::HeapSizeBuckets(buckets).to_string();
        assert!(line.starts_with("Heap size buckets:"), "{line}");
        let tokens: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(tokens.len(), 7, "{line}");
        assert_eq!(tokens[0], "Heap", "{line}");
        assert_eq!(tokens[1], "size", "{line}");
        assert_eq!(tokens[2], "buckets:", "{line}");
        assert!(tokens[3].starts_with("8K="), "{line}");
        let fields: HashMap<_, _> = tokens[3..]
            .iter()
            .filter_map(|part| part.split_once('='))
            .collect();
        assert_eq!(fields.get("8K"), Some(&"4.00MiB(50.0%)"), "{line}");
        assert_eq!(fields.get(">256K"), Some(&"3.00MiB(37.5%)"), "{line}");
        assert_eq!(fields.get("32B"), Some(&"1.00MiB(12.5%)"), "{line}");
        assert_eq!(fields.get("total"), Some(&"8.00MiB"), "{line}");
    }

    #[test]
    fn gpu_live_line_appends_pool_and_deferred_diagnostics() {
        let breakdown = ruffle_render::backend::GpuLiveBreakdown {
            bmp_count: 2,
            bmp_logical_bytes: 1024 * 1024,
            bmp_aligned_bytes: 2 * 1024 * 1024,
            empty_count: 1,
            empty_logical_bytes: 512 * 1024,
            empty_aligned_bytes: 1024 * 1024,
            pool_count: 3,
            pool_logical_bytes: 3 * 1024 * 1024,
            pool_aligned_bytes: 4 * 1024 * 1024,
            pb_tex_count: 1,
            pb_tex_bytes: 256 * 1024,
            mesh_buf_count: 4,
            mesh_buf_bytes: 128 * 1024,
            other_buf_count: 5,
            other_buf_bytes: 64 * 1024,
            pool_idle_bytes: 6 * 1024 * 1024,
            pool_active_bytes: 1536 * 1024,
            deferred_texture_count: 7,
            deferred_texture_bytes: 2 * 1024 * 1024,
            deferred_buffer_count: 8,
            deferred_buffer_bytes: 512 * 1024,
            empty_pooled_count: 9,
            empty_pooled_bytes: 5 * 1024 * 1024,
        };
        let line = super::GpuLiveLine(breakdown).to_string();
        assert!(line.starts_with("GPU live: "), "{line}");
        let fields: HashMap<_, _> = line.split_whitespace().filter_map(|part| part.split_once('=')).collect();
        for (key, value) in [
            ("pool_idle_mib", "6.0"),
            ("pool_active_mib", "1.5"),
            ("deferred_tex_count", "7"),
            ("deferred_tex_mib", "2.0"),
            ("deferred_buf_count", "8"),
            ("deferred_buf_mib", "0.5"),
            ("empty_pool", "9(5.0MiB)"),
        ] {
            assert_eq!(fields.get(key), Some(&value), "{key} in {line}");
        }
        // The legacy totals must stay untouched by the appended counters:
        // log = 1 + 0.5 + 3 + 0.25 + 0.125 + 0.0625 MiB, al = 2 + 1 + 4 + same tails.
        assert_eq!(fields.get("total_log"), Some(&"4.9MiB"), "{line}");
        assert_eq!(fields.get("total_al"), Some(&"7.4MiB"), "{line}");
        let default_line = super::GpuLiveLine(ruffle_render::backend::GpuLiveBreakdown::default()).to_string();
        assert!(default_line.contains("pool_idle_mib=0.0"), "{default_line}");
        assert!(default_line.contains("deferred_tex_count=0"), "{default_line}");
        assert!(default_line.contains("deferred_buf_mib=0.0"), "{default_line}");
        assert!(default_line.contains("empty_pool=0(0.0MiB)"), "{default_line}");
    }

    #[test]
    fn private_vm_line_appends_region_counts_and_top_regions() {
        let breakdown = PrivateVmBreakdown {
            private_commit_bytes: 64 * 1024 * 1024,
            mapped_commit_bytes: 8 * 1024 * 1024,
            image_commit_bytes: 4 * 1024 * 1024,
            small_private_bytes: 1024 * 1024,
            mid_private_bytes: 3 * 1024 * 1024,
            large_private_bytes: 16 * 1024 * 1024,
            huge_private_bytes: 44 * 1024 * 1024,
            top_private_region_bytes: 32 * 1024 * 1024,
            private_region_count: 9,
            large_private_region_count: 2,
            huge_private_region_count: 1,
            top_private_regions_mib: [32, 12, 4, 3, 1, 0, 0, 0],
        };
        let line = super::PrivateVmLine(breakdown).to_string();
        assert!(line.starts_with("Private VM breakdown: "), "{line}");
        assert!(line.contains("priv=64.0MiB(regs=9)"), "{line}");
        assert!(line.contains("large_regs=2"), "{line}");
        assert!(line.contains("huge_regs=1"), "{line}");
        assert!(line.contains("top8=[32,12,4,3,1,0,0,0]"), "{line}");
        let fields: HashMap<_, _> = line.split_whitespace().filter_map(|part| part.split_once('=')).collect();
        assert_eq!(fields.get("large_regs"), Some(&"2"), "{line}");
        assert_eq!(fields.get("huge_regs"), Some(&"1"), "{line}");
        let empty = super::PrivateVmLine(PrivateVmBreakdown::default()).to_string();
        assert!(empty.contains("large_regs=0"), "{empty}");
        assert!(empty.contains("huge_regs=0"), "{empty}");
        assert!(empty.contains("top8=[0,0,0,0,0,0,0,0]"), "{empty}");
    }

    #[test]
    fn profiler_window_steps_independently_and_restarts() {
        let mut count = 0;
        assert!(!next_profile_window(&mut count, 3));
        assert!(!next_profile_window(&mut count, 3));
        assert!(next_profile_window(&mut count, 3));
        assert_eq!(count, 0);
        assert!(!next_profile_window(&mut count, 3));
        assert!(next_profile_window(&mut count, 1));
        assert_eq!(count, 0);
    }

    #[test]
    fn diagnostic_window_formats_quantiles_and_discarded() {
        let mut window = DiagnosticWindow::default();
        assert!(window.record(42, "gc_step", f64::NAN).is_none());
        assert!(window.record(42, "gc_step", -1.0).is_none());
        for i in 0..299 {
            assert!(window.record(42, "gc_step", i as f64).is_none());
        }
        let line = window.record(42, "gc_step", 299.0).unwrap();
        assert_eq!(line, "frame diagnostics: CPU player_id=42 stage=\"gc_step\" n=300 mean_ms=149.500 p95_ms=284.000 max_ms=299.000 discarded=2 p99_ms=296.000");
        assert_eq!(window.len, 0);
        assert_eq!(window.discarded, 0);
    }

    #[test]
    fn large_gc_debt_is_paid_incrementally_and_finishes() {
        let marker = Rc::new(());
        let mut arena = Arena::<Rootable![()]>::new(|_| ());
        arena.mutate(|mc, _| {
            for _ in 0..60_000 {
                Gc::new(mc, Static(Rc::clone(&marker)));
            }
            mc.metrics().adjust_debt(120_000.0);
        });
        assert!(!collect_gc_incrementally(&mut arena));
        assert!(Rc::strong_count(&marker) > 1);
        let finished = (0..100).any(|_| collect_gc_incrementally(&mut arena));
        assert!(
            finished,
            "phase={:?}, objects={}, debt={}",
            arena.collection_phase(),
            arena.metrics().total_gc_count(),
            arena.metrics().allocation_debt(),
        );
        assert_eq!(Rc::strong_count(&marker), 1);
        assert!(!collect_gc_incrementally(&mut arena));
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum RunState {
    Playing,
    Suspended,
    Stepping,
}

pub struct Player {
    /// The version of the player we're emulating.
    ///
    /// This serves a few purposes, primarily for compatibility:
    ///
    /// * ActionScript can query the player version, ostensibly for graceful
    ///   degradation on older platforms. Certain SWF files broke with the
    ///   release of Flash Player 10 because the version string contains two
    ///   digits. This allows the user to play those old files.
    /// * Player-specific behavior that was not properly versioned in Flash
    ///   Player can be enabled by setting a particular player version.
    player_version: u8,

    /// The runtime we're emulating (Flash Player or Adobe AIR).
    /// In Adobe AIR mode, additional classes are available
    #[expect(unused)]
    player_runtime: PlayerRuntime,

    /// Whether we're emulating the release or the debug build.
    player_mode: PlayerMode,

    run_state: RunState,
    needs_render: bool,

    renderer: Box<dyn RenderBackend>,
    audio: Box<dyn AudioBackend>,
    navigator: Box<dyn NavigatorBackend>,
    storage: Box<dyn StorageBackend>,
    log: Box<dyn LogBackend>,
    ui: Box<dyn UiBackend>,
    video: Box<dyn VideoBackend>,
    locale: Box<dyn LocaleBackend>,

    transform_stack: TransformStack,

    rng: AvmRng,

    gc_arena: Rc<RefCell<GcArena>>,

    frame_rate: f64,
    forced_frame_rate: bool,
    actions_since_timeout_check: u32,

    frame_phase: FramePhase,

    stub_tracker: StubCollection,

    /// A time budget for executing frames.
    /// Gained by passage of time between host frames, spent by executing SWF frames.
    /// This is how we support custom SWF framerates
    /// and compensate for small lags by "catching up" (up to MAX_FRAMES_PER_TICK).
    frame_accumulator: FloatDuration,
    recent_run_frame_timings: VecDeque<f64>,
    frame_update_elapsed: Duration,
    frame_update_count: u32,
    frame_breakdown: SlowFrameBreakdown,
    render_sequence: u64,
    profile_frame_counter: u64,
    diagnostics: FrameDiagnostics,
    maintenance: MaintenanceBudget,
    gc_pressure: GcPressure,
    pressure_sample_time: Instant,
    pressure_last_objects: usize,
    pressure_last_private: Option<u64>,
    pressure_sampled: bool,
    last_pressure_gc: Option<Instant>,
    maintenance_next: u8,
    library_sweep_requested: bool,
    background_memory_mode: bool,
    resource_frame: u64,
    bitmap_budget_bytes: u64,
    cold_resource_frames: u64,
    evicted_shapes: u64,
    evicted_bitmaps: u64,
    evicted_bitmap_caches: u64,
    memory_stats_frame_counter: u16,
    gc_cycles: u64,
    movies_swept: u64,
    sounds_unloaded: u64,

    /// Faked time passage for fooling hand-written busy-loop FPS limiters.
    time_offset: u32,

    input: InputManager,

    mouse_in_stage: bool,
    mouse_position: Point<Twips>,

    /// The current mouse cursor icon.
    mouse_cursor: MouseCursor,
    mouse_cursor_needs_check: bool,

    system: SystemProperties,

    page_url: Option<String>,

    /// The current instance ID. Used to generate default `instanceN` names.
    instance_counter: i32,

    /// Time remaining until the next timer will fire.
    time_til_next_timer: Option<f64>,

    /// The instant at which the SWF was launched.
    start_time: Instant,

    /// The maximum amount of time that can be called before a `Error::ExecutionTimeout`
    /// is raised. This defaults to 15 seconds but can be changed.
    max_execution_duration: Duration,

    /// Self-reference to ourselves.
    ///
    /// This is a weak reference that is upgraded and handed out in various
    /// contexts to other parts of the player. It can be used to ensure the
    /// player lives across `await` calls in async code.
    self_reference: Weak<Mutex<Self>>,

    /// The current frame of the main timeline, if available.
    /// The first frame is frame 1.
    current_frame: Option<u16>,

    /// How Ruffle should load movies.
    load_behavior: LoadBehavior,

    /// The root SWF URL provided to ActionScript. If None,
    /// the actual loaded url will be used
    spoofed_url: Option<String>,

    /// The value of "allowNetworking" param
    allow_networking: NetworkingAccessMode,

    /// Any compatibility rules to apply for this movie.
    compatibility_rules: CompatibilityRules,

    /// Sends notifications back from the core player to the frontend.
    notification_sender: Option<Sender<PlayerNotification>>,

    /// Debug UI windows
    #[cfg(feature = "egui")]
    debug_ui: Rc<RefCell<crate::debug_ui::DebugUi>>,
}

impl Player {
    // This method will panic if called inside an `enter_arena_mut` call.
    fn enter_arena<F, T>(&self, f: F) -> T
    where
        F: for<'gc> FnOnce(&'gc Mutation<'gc>, &'gc GcRootData<'gc>, &'gc Self) -> T,
    {
        let borrow = self.gc_arena.try_borrow().ok();
        let result = borrow.and_then(|arena| {
            arena.mutate(|mc, root| {
                let root = root.data.try_borrow().ok()?;

                // SAFETY: The 'gc lifetime is generative, and can be soundly conflated with
                // the lifetime of shorter borrows, as `&'gc T`s aren't `Collect` and cannot
                // outlive the closure.
                Some(unsafe {
                    let root = &*(root.deref() as *const _);
                    let this = &*(self as *const _);
                    f(mc, root, this)
                })
            })
        });
        result.expect("arena already mutably borrowed")
    }

    // This method will panic if called inside another `enter_arena_mut` call.
    fn enter_arena_mut<F, T>(&mut self, f: F) -> T
    where
        F: for<'gc> FnOnce(&'gc Mutation<'gc>, &'gc mut GcRootData<'gc>, &'gc mut Self) -> T,
    {
        // To allow passing a `&mut Self` to the user-provided function, we avoid borrowing directly from self.
        let arena = Rc::clone(&self.gc_arena);

        // Do not borrow the arena mutably, to keep it accessible while inside a panic handler.
        let borrow = arena.try_borrow().ok();

        let result = borrow.and_then(|arena| {
            arena.mutate(|mc, root| {
                let mut root = root.data.try_borrow_mut(mc).ok()?;

                // SAFETY: The 'gc lifetime is generative, and can be soundly conflated with
                // the lifetime of shorter borrows, as `&'gc T`s aren't `Collect` and cannot
                // outlive the closure.
                Some(unsafe {
                    let root = &mut *(root.deref_mut() as *mut _);
                    let this = &mut *(self as *mut _);
                    f(mc, root, this)
                })
            })
        });
        result.expect("arena already borrowed")
    }

    /// Fetch the root movie.
    ///
    /// This should not be called if a root movie fetch has already been kicked
    /// off.
    ///
    /// `parameters` are *extra* parameters to set on the LoaderInfo -
    /// parameters from `movie_url` query parameters will be automatically added.
    pub fn fetch_root_movie(
        &mut self,
        movie_url: String,
        parameters: Vec<(String, String)>,
        on_metadata: Box<dyn FnOnce(&swf::HeaderExt)>,
    ) {
        self.mutate_with_update_context(|context| {
            let future = crate::loader::load_root_movie(
                context,
                Request::get(movie_url),
                parameters,
                on_metadata,
            );
            context.navigator.spawn_future(future);
        });
    }

    /// Get rough estimate of the max # of times we can update the frame.
    ///
    /// In some cases, we might want to update several times in a row.
    /// For example, if the game runs at 60FPS, but the host runs at 30FPS
    /// Or if for some reason the we miss a couple of frames.
    /// However, if the code is simply slow, this is the opposite of what we want;
    /// If run_frame() consistently takes say 100ms, we don't want `tick` to try to "catch up",
    /// as this will only make it worse.
    ///
    /// This rough heuristic manages this job; for example if average run_frame()
    /// takes more than 1/3 of frame_time, we shouldn't run it more than twice in a row.
    /// This logic is far from perfect, as it doesn't take into account
    /// that things like rendering also take time. But for now it's good enough.
    fn max_frames_per_tick(&self) -> u32 {
        const MAX_FRAMES_PER_TICK: u32 = 5;

        if self.recent_run_frame_timings.is_empty() {
            5
        } else {
            let frame_time = self.frame_time(1000.0);
            let average_run_frame_time = self.recent_run_frame_timings.iter().sum::<f64>()
                / self.recent_run_frame_timings.len() as f64;
            ((frame_time / average_run_frame_time) as u32).clamp(1, MAX_FRAMES_PER_TICK)
        }
    }

    fn add_frame_timing(&mut self, elapsed: f64) {
        self.recent_run_frame_timings.push_back(elapsed);
        if self.recent_run_frame_timings.len() >= 10 {
            self.recent_run_frame_timings.pop_front();
        }
    }

    fn frame_time(&self, time_unit: f64) -> f64 {
        let frame_rate = self.frame_rate;
        if frame_rate == 0.0 || frame_rate.is_nan() {
            0.0
        } else {
            time_unit / frame_rate
        }
    }

    /// Returns the duration of a single frame.
    fn frame_duration(&self) -> FloatDuration {
        FloatDuration::from_millis(self.frame_time(1000.0))
    }

    pub fn tick(&mut self, dt: FloatDuration) {
        self.maintenance.begin_tick();
        if !self.is_playing() {
            self.maintenance.end_tick();
            return;
        }
        let frame_timer = Instant::now();

        self.frame_accumulator += dt;
        let frame_duration = self.frame_duration();

        let max_frames_per_tick = self.max_frames_per_tick();
        let mut frame = 0;

        while frame < max_frames_per_tick && self.frame_accumulator >= frame_duration {
            let timer = Instant::now();
            self.run_frame();
            // Keep fractional milliseconds when estimating the catch-up budget.
            let elapsed = FloatDuration::from_std(timer.elapsed()).as_millis();

            self.add_frame_timing(elapsed);

            self.frame_accumulator -= frame_duration;
            frame += 1;
            // The script probably tried implementing an FPS limiter with a busy loop.
            // We fooled the busy loop by pretending that more time has passed that actually did.
            // Then we need to actually pass this time, by decreasing frame_accumulator
            // to delay the future frame.
            if self.time_offset > 0 {
                self.frame_accumulator -= FloatDuration::from_millis(self.time_offset as f64);
            }

            // If we are stepping a single frame, immediately suspend ourselves.
            if self.run_state == RunState::Stepping {
                self.set_run_state(RunState::Suspended);
                break;
            }
        }

        // Now that we're done running code,
        // we can stop pretending that more time passed than actually did.
        // Note: update_timers(dt) doesn't need to see this either.
        // Timers will run at correct times and see correct time.
        // Also note that in Flash, a blocking busy loop would delay setTimeout
        // and cancel some setInterval callbacks, but here busy loops don't block
        // so timer callbacks won't get cancelled/delayed.
        self.time_offset = 0;

        // Sanity: If we had too many frames to tick, just reset the accumulator
        // to prevent running at turbo speed.
        if self.frame_accumulator >= frame_duration {
            self.frame_accumulator = FloatDuration::ZERO;
        }

        // Adjust playback speed for next frame to stay in sync with timeline audio tracks ("stream" sounds).
        let cur_frame_offset = self.frame_accumulator.as_millis();
        let audio_started = Instant::now();
        let audio_skew = self.mutate_with_update_context(|context| {
            context
                .audio_manager
                .audio_skew_time(context.audio, cur_frame_offset)
        });
        self.frame_accumulator += FloatDuration::from_secs(audio_skew);
        self.frame_breakdown.audio_us += elapsed_us(audio_started);

        let started = Instant::now();
        self.update_sockets();
        self.frame_breakdown.socket_us += elapsed_us(started);
        let started = Instant::now();
        self.update_net_connections();
        self.frame_breakdown.net_conn_us += elapsed_us(started);
        let started = Instant::now();
        self.update_workers();
        self.frame_breakdown.worker_us += elapsed_us(started);
        let started = Instant::now();
        self.update_timers(dt);
        self.frame_breakdown.timer_us += elapsed_us(started);
        let started = Instant::now();
        self.update(|context| {
            StreamManager::tick(context, dt);
        });
        self.frame_breakdown.stream_us += elapsed_us(started);
        let started = Instant::now();
        self.audio.tick();
        self.frame_breakdown.audio_us += elapsed_us(started);
        self.accumulate_tick_timing(frame_timer.elapsed(), frame);
        self.maintenance.end_tick();
    }

    /// Switch renderer/GC/bitmap-cache bounds for host backgrounding.
    ///
    /// The frame loop keeps running at the normal rate (no 0-FPS mode):
    /// entering background forwards the mode to the renderer so idle GPU
    /// pools drain through ordinary per-frame maintenance, injects one
    /// gentle GC debt cycle (same formula as `sample_gc_pressure`) that
    /// the existing budgeted incremental GC repays frame by frame, and
    /// enables bounded release of effectively-invisible bitmap caches in
    /// `run_maintenance_step`. Leaving background restores foreground
    /// bounds exactly. No-op when the mode is unchanged.
    pub fn set_background_memory_mode(&mut self, enabled: bool) {
        if self.background_memory_mode == enabled {
            return;
        }
        self.background_memory_mode = enabled;
        self.renderer.set_background_memory_mode(enabled);
        if enabled {
            let arena = self.gc_arena.borrow();
            if arena.collection_phase() == gc_arena::arena::CollectionPhase::Sleeping {
                let metrics = arena.metrics();
                let target = metrics.total_gc_count().max(256) as f64 * 2.0;
                metrics.adjust_debt((target - metrics.allocation_debt()).max(0.0));
            }
        }
    }

    pub fn background_memory_mode(&self) -> bool {
        self.background_memory_mode
    }
    fn accumulate_tick_timing(&mut self, elapsed: Duration, frames: u32) {
        self.frame_update_elapsed += elapsed;
        self.frame_update_count = self.frame_update_count.saturating_add(frames);
        self.frame_breakdown.ticks = self.frame_breakdown.ticks.saturating_add(1);
    }

    pub fn time_til_next_timer(&self) -> Option<f64> {
        self.time_til_next_timer
    }

    /// Returns the approximate duration of time until the next frame is due to run.
    /// This is only an approximation to be used for sleep durations.
    pub fn time_til_next_frame(&self) -> Duration {
        let frame_duration = self.frame_duration();
        let mut time_til_next = if self.frame_accumulator.as_millis() <= 0.0 {
            frame_duration
        } else if self.frame_accumulator >= frame_duration {
            FloatDuration::ZERO
        } else {
            frame_duration - self.frame_accumulator
        };

        if let Some(time_til_next_timer) = self.time_til_next_timer {
            time_til_next = time_til_next.min(FloatDuration::from_millis(time_til_next_timer));
        }

        time_til_next.max(FloatDuration::ZERO).to_std()
    }

    pub fn is_playing(&self) -> bool {
        match self.run_state {
            RunState::Playing | RunState::Stepping => true,
            RunState::Suspended => false,
        }
    }

    pub fn mouse_in_stage(&self) -> bool {
        self.mouse_in_stage
    }

    pub fn set_mouse_in_stage(&mut self, is_in: bool) {
        self.mouse_in_stage = is_in;
    }

    pub fn mouse_cursor(&self) -> MouseCursor {
        self.mouse_cursor
    }

    /// Returns the master volume of the player. 1.0 is 100% volume.
    ///
    /// The volume is linear and not adapted for logarithmic hearing.
    pub fn volume(&self) -> f32 {
        self.audio.volume()
    }

    /// Sets the master volume of the player. 1.0 is 100% volume.
    ///
    /// The volume should be linear and not adapted for logarithmic hearing.
    pub fn set_volume(&mut self, volume: f32) {
        self.audio.set_volume(volume)
    }

    pub fn prepare_context_menu(&mut self) -> Vec<ContextMenuItem> {
        self.mutate_with_update_context(|context| {
            if !context.stage.show_menu() {
                return vec![];
            }

            let display_obj = Player::get_context_menu_display_object(context);

            let menu = if let Some(obj) = display_obj.and_then(|obj| obj.object1()) {
                let mut activation =
                    Activation::from_stub(context, ActivationIdentifier::root("[ContextMenu]"));
                let menu_object = if let Ok(Value::Object(menu)) =
                    obj.get(istr!("menu"), &mut activation)
                {
                    if let Ok(Value::Object(on_select)) =
                        menu.get(istr!("onSelect"), &mut activation)
                    {
                        Self::run_context_menu_custom_callback(menu, on_select, activation.context);
                    }
                    Some(menu)
                } else {
                    None
                };

                crate::avm1::make_context_menu_state(menu_object, display_obj, &mut activation)
            } else if let Some(hit_obj) = display_obj.and_then(|obj| obj.object2()) {
                let mut activation = Avm2Activation::from_nothing(context);

                let menu_object = display_obj
                    .expect("Root is confirmed to exist here")
                    .as_interactive()
                    .map(|iobj| iobj.context_menu())
                    .and_then(|v| v.as_object());

                if let Some(menu_object) = menu_object {
                    // TODO: contextMenuOwner and mouseTarget might not be the same
                    let context_menu_event_cls = activation.avm2().classes().contextmenuevent;
                    let menu_select_string = istr!("menuSelect");
                    let menu_evt = Avm2EventObject::from_class_and_args(
                        &mut activation,
                        context_menu_event_cls,
                        &[
                            menu_select_string.into(),
                            false.into(),
                            false.into(),
                            hit_obj.into(),
                            hit_obj.into(),
                        ],
                    );

                    Avm2::dispatch_event(activation.context, menu_evt, menu_object);
                }

                crate::avm2::make_context_menu_state(menu_object, display_obj, &mut activation)
            } else {
                // no AVM1 or AVM2 object - so just prepare the builtin items
                let mut menu = ContextMenuState::new();
                let builtin_items = BuiltInItemFlags::for_stage(context.stage);
                menu.build_builtin_items(builtin_items, context);
                menu
            };

            let ret = menu.info().clone();
            *context.current_context_menu = Some(menu);
            ret
        })
    }

    pub fn clear_custom_menu_items(&mut self) {
        self.enter_arena_mut(|_, gc_root, _| {
            gc_root.current_context_menu = None;
        });
    }

    pub fn run_context_menu_callback(&mut self, index: usize) {
        self.mutate_with_update_context(|context| {
            let menu = &context.current_context_menu;
            if let Some(menu) = menu {
                match menu.callback(index) {
                    ContextMenuCallback::Avm1 { item, callback } => {
                        Self::run_context_menu_custom_callback(*item, *callback, context)
                    }
                    ContextMenuCallback::Play => Self::toggle_play_root_movie(context),
                    ContextMenuCallback::Forward => Self::forward_root_movie(context),
                    ContextMenuCallback::Back => Self::back_root_movie(context),
                    ContextMenuCallback::Rewind => Self::rewind_root_movie(context),
                    ContextMenuCallback::Avm2 { item } => {
                        if let Some(display_obj) = menu.get_display_object() {
                            let menu_item = *item;
                            let mut activation = Avm2Activation::from_nothing(context);

                            let menu_obj = display_obj
                                .as_interactive()
                                .map(|iobj| iobj.context_menu())
                                .and_then(|v| v.as_object());

                            if menu_obj.is_some() {
                                // TODO: contextMenuOwner and mouseTarget might not be the same (see above comment)
                                let context_menu_event_cls =
                                    activation.avm2().classes().contextmenuevent;
                                let menu_item_select_string = istr!("menuItemSelect");
                                let menu_evt = Avm2EventObject::from_class_and_args(
                                    &mut activation,
                                    context_menu_event_cls,
                                    &[
                                        menu_item_select_string.into(),
                                        false.into(),
                                        false.into(),
                                        display_obj.object2_or_null(),
                                        display_obj.object2_or_null(),
                                    ],
                                );

                                Avm2::dispatch_event(context, menu_evt, menu_item);
                            }
                        }
                    }
                    ContextMenuCallback::QualityLow => {
                        context.stage.set_quality(context, StageQuality::Low)
                    }
                    ContextMenuCallback::QualityMedium => {
                        context.stage.set_quality(context, StageQuality::Medium)
                    }
                    ContextMenuCallback::QualityHigh => {
                        context.stage.set_quality(context, StageQuality::High)
                    }
                    ContextMenuCallback::TextControl { code, text } => {
                        text.text_control_input(*code, context)
                    }
                    _ => {}
                }
                Self::run_actions(context);
            }
        });
    }

    fn run_context_menu_custom_callback<'gc>(
        item: Object<'gc>,
        callback: Object<'gc>,
        context: &mut UpdateContext<'gc>,
    ) {
        if let Some(menu_state) = context.current_context_menu
            && let Some(display_object) = menu_state.get_display_object()
        {
            let mut activation = Activation::from_nothing(
                context,
                ActivationIdentifier::root("[Context Menu Callback]"),
                display_object,
            );

            let params = [display_object.object1_or_undef(), Value::Object(item)];

            let _ = callback.call(
                "[Context Menu Callback]",
                &mut activation,
                Value::Undefined,
                &params,
            );
        }
    }

    ///Returns the first display object that the mouse is hovering over that has a custom context menu. Returns root if none is found.
    fn get_context_menu_display_object<'gc>(
        context: &mut UpdateContext<'gc>,
    ) -> Option<DisplayObject<'gc>> {
        let mut picked_obj =
            run_mouse_pick(context, false).map(|picked_obj| picked_obj.as_displayobject());

        while let Some(display_obj) = picked_obj {
            if let Some(obj) = display_obj.object1() {
                let mut activation =
                    Activation::from_stub(context, ActivationIdentifier::root("[ContextMenu]"));

                if let Ok(Value::Object(_)) = obj.get(istr!("menu"), &mut activation) {
                    return Some(display_obj);
                }
            }

            picked_obj = display_obj.parent();
        }

        context.stage.root_clip()
    }

    pub fn is_fullscreen(&mut self) -> bool {
        self.mutate_with_update_context(|context| {
            context.stage.display_state() != StageDisplayState::Normal
        })
    }

    pub fn set_fullscreen(&mut self, is_fullscreen: bool) {
        self.mutate_with_update_context(|context| {
            let display_state = if is_fullscreen {
                StageDisplayState::FullScreen
            } else {
                StageDisplayState::Normal
            };
            context.stage.set_display_state(context, display_state);
        });
    }

    fn toggle_play_root_movie(context: &mut UpdateContext<'_>) {
        if let Some(mc) = context
            .stage
            .root_clip()
            .and_then(|root| root.as_movie_clip())
        {
            if mc.playing() {
                mc.stop(context);
            } else {
                mc.play();
            }
        }
    }
    fn rewind_root_movie(context: &mut UpdateContext<'_>) {
        if let Some(mc) = context
            .stage
            .root_clip()
            .and_then(|root| root.as_movie_clip())
        {
            let goto_info = GotoInfo {
                frame: 1,
                stop_or_play: StopOrPlay::Stop,
            };

            mc.goto_frame(context, goto_info);
        }
    }
    fn forward_root_movie(context: &mut UpdateContext<'_>) {
        if let Some(mc) = context
            .stage
            .root_clip()
            .and_then(|root| root.as_movie_clip())
        {
            mc.next_frame(context);
        }
    }
    fn back_root_movie(context: &mut UpdateContext<'_>) {
        if let Some(mc) = context
            .stage
            .root_clip()
            .and_then(|root| root.as_movie_clip())
        {
            mc.prev_frame(context);
        }
    }

    fn set_run_state(&mut self, state: RunState) {
        let play_audio = match state {
            RunState::Playing => true,
            RunState::Suspended => false,
            // Do not run audio when stepping frame-by-frame,
            // to avoid unpleasant short bursts of sound.
            RunState::Stepping => false,
        };

        if play_audio {
            // Allow auto-play after user gesture for web backends.
            self.audio.play();
        } else {
            self.audio.pause();
        }

        self.run_state = state;
    }

    pub fn set_is_playing(&mut self, v: bool) {
        self.set_run_state(if v {
            RunState::Playing
        } else {
            RunState::Suspended
        });
    }

    pub fn suspend_after_next_frame(&mut self) {
        self.set_run_state(RunState::Stepping);
    }

    pub fn needs_render(&self) -> bool {
        self.needs_render
    }

    pub fn background_color(&mut self) -> Option<Color> {
        self.mutate_with_update_context(|context| context.stage.background_color())
    }

    pub fn set_background_color(&mut self, color: Option<Color>) {
        self.mutate_with_update_context(|context| context.stage.set_background_color(color))
    }

    pub fn letterbox(&mut self) -> Letterbox {
        self.mutate_with_update_context(|context| context.stage.letterbox())
    }

    pub fn set_letterbox(&mut self, letterbox: Letterbox) {
        self.mutate_with_update_context(|context| context.stage.set_letterbox(letterbox))
    }

    pub fn movie_width(&mut self) -> u32 {
        self.mutate_with_update_context(|context| context.stage.movie_size().0)
    }

    pub fn movie_height(&mut self) -> u32 {
        self.mutate_with_update_context(|context| context.stage.movie_size().1)
    }

    pub fn viewport_dimensions(&mut self) -> ViewportDimensions {
        self.mutate_with_update_context(|context| context.renderer.viewport_dimensions())
    }

    pub fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        self.mutate_with_update_context(|context| {
            context.renderer.set_viewport_dimensions(dimensions);
            context.stage.build_matrices(context);
        });

        // Flash Player renders right away when the viewport is resized,
        // without waiting for the next frame.
        self.needs_render = true;
    }

    pub fn set_show_menu(&mut self, show_menu: bool) {
        self.mutate_with_update_context(|context| {
            let stage = context.stage;
            stage.set_show_menu(show_menu);
        })
    }

    /// Set whether the Stage's display state can be changed.
    pub fn set_allow_fullscreen(&mut self, allow_fullscreen: bool) {
        self.mutate_with_update_context(|context| {
            let stage = context.stage;
            stage.set_allow_fullscreen(allow_fullscreen);
        })
    }

    pub fn quality(&mut self) -> StageQuality {
        self.mutate_with_update_context(|context| context.stage.quality())
    }

    pub fn set_quality(&mut self, quality: StageQuality) {
        self.mutate_with_update_context(|context| {
            context.stage.set_quality(context, quality);
        })
    }

    pub fn set_window_mode(&mut self, window_mode: &str) {
        self.mutate_with_update_context(|context| {
            let stage = context.stage;
            if let Ok(window_mode) = WindowMode::from_str(window_mode) {
                stage.set_window_mode(window_mode);
            }
        })
    }

    pub fn scale_mode(&mut self) -> StageScaleMode {
        self.mutate_with_update_context(|context| context.stage.scale_mode())
    }

    pub fn set_scale_mode(&mut self, scale_mode: StageScaleMode) {
        self.mutate_with_update_context(|context| {
            context.stage.set_scale_mode(context, scale_mode, false);
        })
    }

    pub fn forced_scale_mode(&mut self) -> bool {
        self.mutate_with_update_context(|context| context.stage.forced_scale_mode())
    }

    pub fn set_forced_scale_mode(&mut self, force: bool) {
        self.mutate_with_update_context(|context| {
            context.stage.set_forced_scale_mode(force);
        })
    }

    /// Handle an event sent into the player from the external windowing system
    /// or an HTML element.
    pub fn handle_event(&mut self, event: PlayerEvent) -> bool {
        match event {
            PlayerEvent::FocusGained | PlayerEvent::FocusLost => self.handle_focus_event(event),
            PlayerEvent::KeyDown { .. }
            | PlayerEvent::KeyUp { .. }
            | PlayerEvent::MouseMove { .. }
            | PlayerEvent::MouseUp { .. }
            | PlayerEvent::MouseDown { .. }
            | PlayerEvent::MouseLeave
            | PlayerEvent::MouseWheel { .. }
            | PlayerEvent::GamepadButtonDown { .. }
            | PlayerEvent::GamepadButtonUp { .. }
            | PlayerEvent::Ime { .. }
            | PlayerEvent::TextInput { .. }
            | PlayerEvent::TextControl { .. } => self.handle_input_event(event),
        }
    }

    fn handle_focus_event(&mut self, event: PlayerEvent) -> bool {
        if let PlayerEvent::FocusLost = event {
            self.mutate_with_update_context(|context| {
                let focus_tracker = context.focus_tracker;
                focus_tracker.reset_focus(context);
            });
        }

        true
    }

    /// Input event handling is a complicated affair, involving several different
    /// concerns that need to resolve with specific priority.
    ///
    /// 0. Transform gamepad button events into key events.
    /// 1. If the incoming event is text input or key input that could be
    ///    related to text input (e.g. pressing a letter key), we dispatch a
    ///    key press event onto the stage.
    /// 2. If the event from step 3 was not handled, we check if an `EditText`
    ///    object is in focus and dispatch a text-control event to said object.
    /// 3. If the incoming event is text input, and neither step 3 nor step 4
    ///    resulted in an event being handled, we dispatch a text input event
    ///    to the currently focused `EditText` (if present).
    /// 4. Regardless of all prior event handling, we dispatch the event
    ///    through the stage normally.
    /// 5. Then, we dispatch the event through AVM1 global listener objects.
    /// 6. The AVM1 action queue is drained.
    /// 7. Mouse state is updated. This triggers button rollovers, which are a
    ///    second wave of event processing.
    fn handle_input_event(&mut self, event: PlayerEvent) -> bool {
        let mut player_event_handled = false;
        let prev_mouse_buttons = self.input.get_mouse_down_buttons();
        let Some(event) = self.input.process_event(event) else {
            return false;
        };

        let changed_mouse_buttons = self
            .input
            .get_mouse_down_buttons()
            .symmetric_difference(prev_mouse_buttons);

        self.mutate_with_update_context(|context| {
            let button_event = ButtonKeyCode::from_input_event(&event)
                .map(|key_code| ClipEvent::KeyPress { key_code });

            if let InputEvent::KeyDown {
                key_code,
                key_char,
                key_location,
            }
            | InputEvent::KeyUp {
                key_code,
                key_char,
                key_location,
            } = &event
            {
                let ctrl_key = context.input.is_key_down(KeyCode::CONTROL);
                let alt_key = context.input.is_key_down(KeyCode::ALT);
                let shift_key = context.input.is_key_down(KeyCode::SHIFT);

                let mut activation = Avm2Activation::from_nothing(context);

                let event_name = match event {
                    InputEvent::KeyDown { .. } => istr!("keyDown"),
                    InputEvent::KeyUp { .. } => istr!("keyUp"),
                    _ => unreachable!(),
                };

                let keyboardevent_class = activation.avm2().classes().keyboardevent;

                // ctrlKey and controlKey can be different from each other on Mac.
                // commandKey should be supported.
                let keyboard_event = Avm2EventObject::from_class_and_args(
                    &mut activation,
                    keyboardevent_class,
                    &[
                        event_name.into(),                       /* type */
                        true.into(),                             /* bubbles */
                        false.into(),                            /* cancelable */
                        key_char.map_or(0, |c| c as u32).into(), /* charCode */
                        key_code.value().into(),                 /* keyCode */
                        (*key_location as u32).into(),           /* keyLocation */
                        ctrl_key.into(),                         /* ctrlKey */
                        alt_key.into(),                          /* altKey */
                        shift_key.into(),                        /* shiftKey */
                        ctrl_key.into(),                         /* controlKey */
                    ],
                );

                let target_object = activation
                    .context
                    .focus_tracker
                    .get()
                    .map(|o| o.as_displayobject())
                    .unwrap_or_else(|| activation.context.stage.into());

                if target_object.movie().is_action_script_3() {
                    let target = target_object
                        .object2()
                        .expect("DisplayObject was not constructed!");

                    Avm2::dispatch_event(activation.context, keyboard_event, target.into());
                }
            }

            // Propagate clip events.
            let (clip_event, listener) = match &event {
                InputEvent::KeyDown { .. } => (
                    Some(ClipEvent::KeyDown),
                    Some((istr!(context, "Key"), istr!(context, "onKeyDown"), vec![])),
                ),
                InputEvent::KeyUp { .. } => (
                    Some(ClipEvent::KeyUp),
                    Some((istr!(context, "Key"), istr!(context, "onKeyUp"), vec![])),
                ),
                InputEvent::MouseMove { .. } => (
                    Some(ClipEvent::MouseMove),
                    Some((
                        istr!(context, "Mouse"),
                        istr!(context, "onMouseMove"),
                        vec![],
                    )),
                ),
                InputEvent::MouseUp {
                    button: MouseButton::Left,
                    ..
                } => (
                    Some(ClipEvent::MouseUp),
                    Some((istr!(context, "Mouse"), istr!(context, "onMouseUp"), vec![])),
                ),
                InputEvent::MouseDown {
                    button: MouseButton::Left,
                    ..
                } => (
                    Some(ClipEvent::MouseDown),
                    Some((
                        istr!(context, "Mouse"),
                        istr!(context, "onMouseDown"),
                        vec![],
                    )),
                ),
                InputEvent::MouseWheel { delta } => {
                    let delta = Value::from(delta.lines());
                    (
                        None,
                        Some((
                            istr!(context, "Mouse"),
                            istr!(context, "onMouseWheel"),
                            vec![delta],
                        )),
                    )
                }
                InputEvent::MouseUp {
                    button: MouseButton::Right,
                    ..
                } => (Some(ClipEvent::RightMouseUp), None),
                InputEvent::MouseDown {
                    button: MouseButton::Right,
                    ..
                } => (Some(ClipEvent::RightMouseDown), None),
                InputEvent::MouseUp {
                    button: MouseButton::Middle,
                    ..
                } => (Some(ClipEvent::MiddleMouseUp), None),
                InputEvent::MouseDown {
                    button: MouseButton::Middle,
                    ..
                } => (Some(ClipEvent::MiddleMouseDown), None),
                _ => (None, None),
            };

            // Fire clip event on all clips.
            if let Some(clip_event) = clip_event
                && context.stage.handle_clip_event(context, clip_event) == ClipEventResult::Handled
            {
                player_event_handled = true;
            }

            // Fire event listener on appropriate object
            if let Some((listener_type, event_name, args)) = listener
                && let Some(root_clip) = context.stage.root_clip()
            {
                context.action_queue.queue_action(
                    root_clip,
                    ActionType::NotifyListeners {
                        listener: listener_type,
                        method: event_name,
                        args,
                    },
                    false,
                );
            }

            // Propagate button events.
            // It has to be done after propagating the clip event,
            // so that KeyPress is always fired after KeyDown.
            let key_press_handled = if let Some(button_event) = button_event {
                context.stage.handle_clip_event(context, button_event) == ClipEventResult::Handled
            } else {
                false
            };

            if key_press_handled {
                player_event_handled = true;
            }

            // KeyPress events take precedence over text input.
            if !key_press_handled && let Some(text) = context.focus_tracker.get_as_edit_text() {
                if let InputEvent::TextInput { codepoint } = &event {
                    text.text_input((*codepoint).to_string(), context);
                }
                if let InputEvent::TextControl { code } = &event {
                    text.text_control_input(*code, context);
                }
                if let InputEvent::Ime(ime) = &event {
                    text.ime(ime.clone(), context);
                }
            }

            // KeyPress events also take precedence over tabbing.
            if !key_press_handled
                && let InputEvent::KeyDown {
                    key_code: KeyCode::TAB,
                    ..
                } = &event
            {
                let reversed = context.input.is_key_down(KeyCode::SHIFT);
                let tracker = context.focus_tracker;
                tracker.cycle(context, reversed);
            }

            // KeyPress events also take precedence over keyboard navigation.
            // Note that keyboard navigation works only when the highlight is visible.
            if !key_press_handled
                && context.focus_tracker.highlight().is_visible()
                && let Some(focus) = context.focus_tracker.get()
            {
                if matches!(
                    &event,
                    InputEvent::KeyDown {
                        key_code: KeyCode::ENTER,
                        ..
                    } | InputEvent::TextInput { codepoint: ' ' }
                ) {
                    // The button/clip is pressed and then immediately released.
                    // We do not have to wait for KeyUp.
                    focus.handle_clip_event(context, ClipEvent::Press { index: 0 });
                    focus.handle_clip_event(context, ClipEvent::Release { index: 0 });
                }

                if let InputEvent::KeyDown { key_code, .. } = &event
                    && let Some(direction) = NavigationDirection::from_key_code(*key_code)
                {
                    let tracker = context.focus_tracker;
                    tracker.navigate(context, direction);
                }
            }

            Self::run_actions(context);
        });

        // Update mouse state.
        if let InputEvent::MouseMove { x, y }
        | InputEvent::MouseDown { x, y, .. }
        | InputEvent::MouseUp { x, y, .. } = event
        {
            let inverse_view_matrix =
                self.mutate_with_update_context(|context| context.stage.inverse_view_matrix());
            let prev_mouse_position = self.mouse_position;
            self.mouse_position = inverse_view_matrix * Point::from_pixels(x, y);

            // Update the dragged object here to keep it constantly in sync with the mouse position.
            self.mutate_with_update_context(|context| {
                Self::update_drag(context);
            });

            let is_mouse_moved = prev_mouse_position != self.mouse_position;

            // This fires button rollover/press events, which should run after the above mouseMove events.
            if self.update_mouse_state(
                changed_mouse_buttons,
                is_mouse_moved,
                &mut player_event_handled,
            ) {
                self.needs_render = true;
            }
        }

        if let InputEvent::MouseWheel { delta } = &event {
            self.mutate_with_update_context(|context| {
                let target = if let Some(over_object) = context.mouse_data.hovered {
                    if over_object.as_displayobject().movie().is_action_script_3()
                        || !over_object.as_displayobject().avm1_removed()
                    {
                        Some(over_object)
                    } else {
                        None
                    }
                } else {
                    Some(context.stage.into())
                };
                if let Some(target) = target {
                    let event = ClipEvent::MouseWheel { delta: *delta };
                    if target.event_dispatch_to_avm2(context, event) == ClipEventResult::Handled {
                        player_event_handled = true;
                    }
                    if target.handle_clip_event(context, event) == ClipEventResult::Handled {
                        player_event_handled = true;
                    }
                }
            });
        }

        if let InputEvent::MouseLeave = event
            && self.update_mouse_state(changed_mouse_buttons, true, &mut player_event_handled)
        {
            self.needs_render = true;
        }

        self.mutate_with_update_context(|context| {
            if Self::should_reset_highlight(context, event) {
                context.focus_tracker.reset_highlight();
            }
        });

        player_event_handled
    }

    fn should_reset_highlight(context: &mut UpdateContext<'_>, event: InputEvent) -> bool {
        if matches!(
            event,
            InputEvent::MouseDown {
                button: MouseButton::Left,
                ..
            }
        ) {
            // Left mouse button down always resets the highlight.
            return true;
        }

        if context.root_swf.version() < 9
            && matches!(
                event,
                InputEvent::MouseDown {
                    button: MouseButton::Left | MouseButton::Right,
                    ..
                } | InputEvent::MouseUp {
                    button: MouseButton::Left | MouseButton::Right,
                    ..
                } | InputEvent::MouseMove { .. }
            )
        {
            // For SWF8 and older, other mouse events also reset the highlight.
            return true;
        }

        false
    }

    /// Update dragged object, if any.
    pub fn update_drag(context: &mut UpdateContext<'_>) {
        if context.mouse_data.updating_drop_target {
            // Prevent stack overflow.
            return;
        }
        let mouse_position = *context.mouse_position;
        if let Some(drag_object) = context.drag_object {
            let display_object = drag_object.display_object;
            if !display_object.movie().is_action_script_3() && display_object.avm1_removed() {
                // Be sure to clear the drag if the object was removed.
                *context.drag_object = None;
                return;
            }

            let local_to_global_matrix = match display_object.parent() {
                Some(parent) => parent.local_to_global_matrix(),
                None => Matrix::IDENTITY,
            };
            let global_to_local_matrix = local_to_global_matrix.inverse().unwrap_or_default();

            let new_position = if drag_object.lock_center {
                let new_position = global_to_local_matrix * mouse_position;
                drag_object.constraint.clamp(new_position)
            } else {
                // TODO: Introduce `DisplayObject::position()`?
                let position = Point::new(display_object.x(), display_object.y());
                let mouse_delta = mouse_position - drag_object.last_mouse_position;
                let new_position = position + global_to_local_matrix * mouse_delta;
                let new_position = drag_object.constraint.clamp(new_position);

                let mouse_delta = local_to_global_matrix * (new_position - position);
                drag_object.last_mouse_position += mouse_delta;

                new_position
            };

            // TODO: Introduce `DisplayObject::set_position()`?
            display_object.set_x(new_position.x);
            display_object.set_y(new_position.y);

            // Update `_droptarget` property of dragged object.
            if let Some(movie_clip) = display_object.as_movie_clip() {
                // Turn the dragged object invisible so that we don't pick it.
                // TODO: This could be handled via adding a `HitTestOptions::SKIP_DRAGGED`.
                let was_visible = display_object.visible();
                display_object.set_visible(context, false);
                // Set `_droptarget` to the object the mouse is hovering over.
                context.mouse_data.updating_drop_target = true;
                let drop_target_object = run_mouse_pick(context, false);
                context.mouse_data.updating_drop_target = false;
                movie_clip.set_drop_target(
                    context.gc(),
                    drop_target_object.map(|d| d.as_displayobject()),
                );
                display_object.set_visible(context, was_visible);
            }
        }
    }

    /// Updates the hover state of buttons.
    fn update_mouse_state(
        &mut self,
        changed_mouse_buttons: EnumSet<MouseButton>,
        is_mouse_moved: bool,
        player_event_handled: &mut bool,
    ) -> bool {
        let mut new_cursor = self.mouse_cursor;
        let mut mouse_cursor_needs_check = self.mouse_cursor_needs_check;
        let mouse_in_stage = self.mouse_in_stage();

        // Determine the display object the mouse is hovering over.
        // Search through levels from top-to-bottom, returning the first display object that is under the mouse.
        let needs_render = self.mutate_with_update_context(|context| {
            // Objects may be hovered using Tab,
            // skip mouse hover when it's not necessary.
            let mut skip_mouse_hover = !is_mouse_moved
                && changed_mouse_buttons.is_empty()
                && context.mouse_data.hovered.is_some();

            let new_over_object = if mouse_in_stage {
                run_mouse_pick(context, true)
            } else {
                None
            };
            let mut events: smallvec::SmallVec<[(InteractiveObject<'_>, ClipEvent); 2]> =
                Default::default();
            let mut suppress_avm2: smallvec::SmallVec<[usize; 2]> = Default::default();
            let mut queued_rollover: Option<InteractiveObject<'_>> = None;
            let avm2_stage = context.stage.movie().is_action_script_3();

            if is_mouse_moved {
                events.push((
                    new_over_object.unwrap_or_else(|| context.stage.into()),
                    ClipEvent::MouseMoveInside,
                ));
            }

            let mut new_over_object_updated = false;
            if let Some(hovered) = context.mouse_data.hovered {
                // Cancel hover if an object is removed from the stage.
                if !hovered.as_displayobject().movie().is_action_script_3()
                    && hovered.as_displayobject().avm1_removed()
                {
                    context.mouse_data.hovered = None;
                    if let Some(new_object) = new_over_object
                        && Self::check_display_object_equality(
                            new_object.as_displayobject(),
                            hovered.as_displayobject(),
                        )
                    {
                        if let Some(state) = hovered.as_displayobject().state() {
                            new_object.as_displayobject().set_state(context, state);
                        }
                        context.mouse_data.hovered = Some(new_object);
                        new_over_object_updated = true;
                    }
                }

                // Ensure that hover is canceled when an object disappears,
                // even if the mouse was idle.
                if !hovered.as_displayobject().visible() {
                    skip_mouse_hover = false;
                }
            }

            if let Some(pressed) = context.mouse_data.pressed
                && !pressed.as_displayobject().movie().is_action_script_3()
                && pressed.as_displayobject().avm1_removed()
            {
                context.mouse_data.pressed = None;
                let mut display_object = None;
                if let Some(root_clip) = context.stage.root_clip() {
                    display_object =
                        Self::find_first_character_instance(root_clip, pressed.as_displayobject());
                }

                if let Some(new_down_object) = display_object {
                    if let Some(state) = pressed.as_displayobject().state() {
                        new_down_object.set_state(context, state);
                    }

                    context.mouse_data.pressed = new_down_object.as_interactive();
                }
            }

            // Update the cursor if the object was removed from the stage.
            if new_cursor != MouseCursor::Arrow {
                let object_removed =
                    context.mouse_data.hovered.is_none() && context.mouse_data.pressed.is_none();
                if !object_removed {
                    mouse_cursor_needs_check = false;
                    if changed_mouse_buttons.contains(MouseButton::Left) {
                        // The object is pressed/released and may be removed immediately, we need to check
                        // in the next frame if it still exists. If it doesn't, we'll update the cursor.
                        mouse_cursor_needs_check = true;
                    }
                } else if mouse_cursor_needs_check {
                    mouse_cursor_needs_check = false;
                    new_cursor = MouseCursor::Arrow;
                } else if !context.input.is_mouse_down(MouseButton::Left)
                    && (is_mouse_moved || changed_mouse_buttons.contains(MouseButton::Left))
                {
                    // In every other case, the cursor remains until the user interacts with the mouse again.
                    new_cursor = MouseCursor::Arrow;
                }
            } else {
                mouse_cursor_needs_check = false;
            }

            let cur_over_object = context.mouse_data.hovered;
            // Check if a new object has been hovered over.
            if !skip_mouse_hover
                && !InteractiveObject::option_ptr_eq(cur_over_object, new_over_object)
            {
                // If the mouse button is down, the object the user clicked on grabs the focus
                // and fires "drag" events.
                if context.input.is_mouse_down(MouseButton::Left) {
                    context.mouse_data.hovered = new_over_object;
                    if let Some(down_object) = context.mouse_data.pressed {
                        if InteractiveObject::option_ptr_eq(
                            context.mouse_data.pressed,
                            cur_over_object,
                        ) {
                            // Dragged from inside the clicked object to the outside.
                            if should_suppress_drag_avm2(
                                avm2_stage,
                                down_object.as_displayobject().movie().is_action_script_3(),
                            ) {
                                suppress_avm2.push(events.len());
                            }
                            events.push((
                                down_object,
                                ClipEvent::DragOut {
                                    to: new_over_object,
                                },
                            ));
                        } else if InteractiveObject::option_ptr_eq(
                            context.mouse_data.pressed,
                            new_over_object,
                        ) {
                            // Dragged from outside the clicked object to the inside.
                            if should_suppress_drag_avm2(
                                avm2_stage,
                                down_object.as_displayobject().movie().is_action_script_3(),
                            ) {
                                suppress_avm2.push(events.len());
                            }
                            events.push((
                                down_object,
                                ClipEvent::DragOver {
                                    from: cur_over_object,
                                },
                            ));
                        }
                    }

                    // While dragging, dispatch hover roll/drag events.
                    // Suppress RollOver/RollOut and DragOver/DragOut events to hovered objects while AVM1 startDrag is active
                    let suppress_hover_events = context.drag_object.is_some()
                        && !context.stage.movie().is_action_script_3();

                    if !suppress_hover_events {
                        // For AVM1, avoid roll events while dragging; only drag events should be emitted.
                        let allow_roll_while_dragging = context.stage.movie().is_action_script_3();

                        if let Some(cur_over_object) = cur_over_object {
                            if allow_roll_while_dragging {
                                events.push((
                                    cur_over_object,
                                    ClipEvent::RollOut {
                                        to: new_over_object,
                                    },
                                ));
                            }
                            if !InteractiveObject::option_ptr_eq(
                                context.mouse_data.pressed,
                                Some(cur_over_object),
                            ) && !cur_over_object
                                .as_displayobject()
                                .movie()
                                .is_action_script_3()
                            {
                                events.push((
                                    cur_over_object,
                                    ClipEvent::DragOut {
                                        to: new_over_object,
                                    },
                                ));
                            }
                        }
                        if let Some(new_over_object) = new_over_object {
                            if allow_roll_while_dragging {
                                events.push((
                                    new_over_object,
                                    ClipEvent::RollOver {
                                        from: cur_over_object,
                                    },
                                ));
                            }
                            if !InteractiveObject::option_ptr_eq(
                                context.mouse_data.pressed,
                                Some(new_over_object),
                            ) && !new_over_object
                                .as_displayobject()
                                .movie()
                                .is_action_script_3()
                            {
                                events.push((
                                    new_over_object,
                                    ClipEvent::DragOver {
                                        from: cur_over_object,
                                    },
                                ));
                            }
                        }
                    }
                } else {
                    // The mouse button is up, so fire rollover states for the object we are hovering over.
                    // Rolled out of the previous object.
                    if let Some(cur_over_object) = cur_over_object {
                        events.push((
                            cur_over_object,
                            ClipEvent::RollOut {
                                to: new_over_object,
                            },
                        ));
                    }
                    // Rolled over the new object.
                    if let Some(new_over_object) = new_over_object {
                        queued_rollover = Some(new_over_object);
                        events.push((
                            new_over_object,
                            ClipEvent::RollOver {
                                from: cur_over_object,
                            },
                        ));
                    }
                }
            }
            if !skip_mouse_hover && !new_over_object_updated {
                context.mouse_data.hovered = new_over_object;
            }

            // This needs set even when the new_over_object hasn't changed,
            // so that the forced cursor, if previously set, can reset properly.
            if is_mouse_moved && context.mouse_data.forced_cursor.is_none() {
                new_cursor =
                    new_over_object.map_or(MouseCursor::Arrow, |o| o.mouse_cursor(context));
            }

            // Handle presses and releases.
            for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
                if !changed_mouse_buttons.contains(button) {
                    continue;
                }

                if context.input.is_mouse_down(button) {
                    let event = match button {
                        MouseButton::Left => ClipEvent::Press {
                            index: context.input.last_click_index(),
                        },
                        MouseButton::Right => ClipEvent::RightPress,
                        MouseButton::Middle => ClipEvent::MiddlePress,
                        _ => unreachable!(),
                    };
                    // Pressed on a hovered object.
                    if let Some(over_object) = context.mouse_data.hovered {
                        events.push((over_object, event));
                        context
                            .mouse_data
                            .set_pressed(button, context.mouse_data.hovered);
                    } else {
                        events.push((context.stage.into(), event));
                    }
                } else {
                    let event = match button {
                        MouseButton::Left => ClipEvent::MouseUpInside,
                        MouseButton::Right => ClipEvent::RightMouseUpInside,
                        MouseButton::Middle => ClipEvent::MiddleMouseUpInside,
                        _ => unreachable!(),
                    };
                    if let Some(over_object) = context.mouse_data.hovered {
                        events.push((over_object, event));
                    } else {
                        events.push((context.stage.into(), event));
                    }

                    let mut released_inside = InteractiveObject::option_ptr_eq(
                        context.mouse_data.pressed(button),
                        context.mouse_data.hovered,
                    );
                    if let Some(down) = context.mouse_data.pressed(button)
                        && let Some(over) = context.mouse_data.hovered
                        && !released_inside
                    {
                        released_inside = Self::check_display_object_equality(
                            down.as_displayobject(),
                            over.as_displayobject(),
                        );
                    }
                    if released_inside {
                        let event = match button {
                            MouseButton::Left => ClipEvent::Release {
                                index: context.input.last_click_index(),
                            },
                            MouseButton::Right => ClipEvent::RightRelease,
                            MouseButton::Middle => ClipEvent::MiddleRelease,
                            _ => unreachable!(),
                        };
                        // Released inside the clicked object.
                        if let Some(down_object) = context.mouse_data.pressed(button) {
                            if button == MouseButton::Left {
                                new_cursor = down_object.mouse_cursor(context);
                            }
                            events.push((down_object, event));
                        } else {
                            events.push((context.stage.into(), event));
                        }
                    } else {
                        let event = match button {
                            MouseButton::Left => ClipEvent::ReleaseOutside,
                            MouseButton::Right => ClipEvent::RightReleaseOutside,
                            MouseButton::Middle => ClipEvent::MiddleReleaseOutside,
                            _ => unreachable!(),
                        };
                        // Released outside the clicked object.
                        if let Some(down_object) = context.mouse_data.pressed(button) {
                            events.push((down_object, event));
                        } else {
                            events.push((context.stage.into(), event));
                        }

                        if button == MouseButton::Left {
                            // The new object is rolled over immediately.
                            if let Some(over_object) = context.mouse_data.hovered {
                                new_cursor = over_object.mouse_cursor(context);
                                if should_suppress_release_outside_rollover_avm2(
                                    over_object.as_displayobject().movie().is_action_script_3(),
                                    avm2_stage,
                                    InteractiveObject::option_ptr_eq(
                                        queued_rollover,
                                        Some(over_object),
                                    ),
                                ) {
                                    suppress_avm2.push(events.len());
                                }
                                events.push((
                                    over_object,
                                    ClipEvent::RollOver {
                                        from: cur_over_object,
                                    },
                                ));
                            } else {
                                new_cursor = MouseCursor::Arrow;
                            }
                        }
                    }
                    context.mouse_data.set_pressed(button, None);
                }
            }

            // Fire any pending mouse events.
            let needs_render = if events.is_empty() {
                false
            } else {
                let mut refresh = false;
                for (index, (object, event)) in events.into_iter().enumerate() {
                    let display_object = object.as_displayobject();
                    if !display_object.avm1_removed() {
                        if object.handle_clip_event(context, event) == ClipEventResult::Handled {
                            *player_event_handled = true;
                        }
                        if matches!(event, ClipEvent::Press { .. }) {
                            Self::update_focus_on_mouse_press(context, display_object);
                        }
                        if !suppress_avm2.contains(&index)
                            && object.event_dispatch_to_avm2(context, event)
                                == ClipEventResult::Handled
                        {
                            *player_event_handled = true;
                        }
                    }
                    if !refresh && event.is_button_event() {
                        let is_button_mode = display_object.as_avm1_button().is_some()
                            || display_object.as_avm2_button().is_some()
                            || display_object
                                .as_movie_clip()
                                .map(|mc| mc.is_button_mode(context))
                                .unwrap_or_default();
                        if is_button_mode {
                            refresh = true;
                        }
                    }
                }
                refresh
            };

            // A cursor forced through `flash.ui.Mouse.cursor`
            // overrides the automatic cursor.
            if let Some(forced) = context.mouse_data.forced_cursor {
                new_cursor = forced;
            }

            Self::run_actions(context);
            needs_render
        });

        // Update mouse cursor if it has changed.
        if new_cursor != self.mouse_cursor {
            self.mouse_cursor = new_cursor;
            self.ui.set_mouse_cursor(new_cursor)
        }
        self.mouse_cursor_needs_check = mouse_cursor_needs_check;

        needs_render
    }

    fn update_focus_on_mouse_press<'gc>(
        context: &mut UpdateContext<'gc>,
        pressed_object: DisplayObject<'gc>,
    ) {
        let tracker = context.focus_tracker;
        let mut pressed_object = pressed_object.as_interactive();
        if InteractiveObject::option_ptr_eq(pressed_object, Some(context.stage.into())) {
            pressed_object = None;
        }

        let should_focus = pressed_object.is_some_and(|int| {
            // AVM2 fires focus change events even if the related object is not focusable
            int.as_displayobject().movie().is_action_script_3()
                || int.is_focusable_by_mouse(context)
        });
        if should_focus {
            tracker.set_by_mouse(pressed_object, context);
        } else if tracker
            .get()
            .is_some_and(|int| int.is_focusable_by_mouse(context))
        {
            // Need to clear the focus if an object focusable by mouse was un-focused.
            tracker.set_by_mouse(None, context);
        }
    }

    //Checks if two displayObjects have the same depth and id and accur in the same movie.s
    fn check_display_object_equality<'gc>(
        object1: DisplayObject<'gc>,
        object2: DisplayObject<'gc>,
    ) -> bool {
        object1.depth() == object2.depth()
            && object1.id() == object2.id()
            && SwfMovie::ptr_eq(&object1.movie(), &object2.movie())
    }
    ///This searches for a display object by it's id.
    ///When a button is being held down but the mouse stops hovering over the object
    ///we need to know if th button is still there after goto.
    //TODO: is there a better place to place next two functions?
    fn find_first_character_instance<'gc>(
        obj: DisplayObject<'gc>,
        previous_object: DisplayObject<'gc>,
    ) -> Option<DisplayObject<'gc>> {
        if let Some(parent) = obj.as_container() {
            for child in parent.iter_render_list() {
                if Self::check_display_object_equality(child, previous_object) {
                    return Some(child);
                }

                let display_object = Self::find_first_character_instance(child, previous_object);
                if display_object.is_some() {
                    return display_object;
                }
            }
        }
        None
    }

    /// Preload all pending movies in the player, including the root movie.
    ///
    /// This should be called periodically with a reasonable execution limit.
    /// By default, the Player will do so after every `run_frame` using a limit
    /// derived from the current frame rate and execution time. Clients that
    /// want synchronous or 'lockstep' preloading may call this function with
    /// an unlimited execution limit.
    ///
    /// Returns true if all preloading work has completed. Clients that want to
    /// simulate a particular load condition or stress chunked loading may use
    /// this in lieu of an unlimited execution limit.
    pub fn preload(&mut self, limit: &mut ExecutionLimit) -> bool {
        self.mutate_with_update_context(|context| {
            let mut did_finish = true;

            if let Some(root) = context
                .stage
                .root_clip()
                .and_then(|root| root.as_movie_clip())
            {
                let was_root_movie_loaded = root.loaded_bytes() as i32 == root.total_bytes();
                did_finish = root.preload(context, limit);
                let is_root_movie_loaded = root.loaded_bytes() as i32 == root.total_bytes();

                // The final `progress` event is fired at the end of the frame, together with
                // `init` and `complete` (see `LoaderInfoObject::fire_init_and_complete_events`).
                if let Some(loader_info) = root
                    .loader_info()
                    .filter(|_| !was_root_movie_loaded && !is_root_movie_loaded)
                {
                    let mut activation = Avm2Activation::from_nothing(context);

                    let progress_evt = Avm2EventObject::progress_event(
                        &mut activation,
                        "progress",
                        root.compressed_loaded_bytes() as usize,
                        root.compressed_total_bytes() as usize,
                    );

                    Avm2::dispatch_event(context, progress_evt, loader_info.into());
                }
            }

            if did_finish {
                did_finish = LoadManager::preload_tick(context, limit);
            }

            Self::run_actions(context);

            did_finish
        })
    }

    #[instrument(level = "debug", skip_all)]
    pub fn run_frame(&mut self) {
        let frame_time = self.frame_time(750_000_000.0);
        let frame_time = Duration::from_nanos(frame_time as u64);
        let (mut execution_limit, may_execute_while_streaming) = match self.load_behavior {
            LoadBehavior::Streaming => (
                ExecutionLimit::with_max_ops_and_time(10000, frame_time),
                true,
            ),
            LoadBehavior::Delayed => (
                ExecutionLimit::with_max_ops_and_time(10000, frame_time),
                false,
            ),
            LoadBehavior::Blocking => (ExecutionLimit::none(), false),
        };
        let started = Instant::now();
        let preload_finished = self.preload(&mut execution_limit);
        if self.maintenance.in_tick {
            self.frame_breakdown.preload_us += elapsed_us(started);
        }

        if !preload_finished && !may_execute_while_streaming {
            return;
        }

        self.resource_frame = self.resource_frame.saturating_add(1);
        let resource_frame = self.resource_frame;
        self.enter_arena(|_, root, _| root.library.set_resource_frame(resource_frame));
        let mut avm2_elapsed = Duration::ZERO;
        self.update(|context| {
            // TODO: Is this order correct?
            let avm2_started = Instant::now();
            run_all_phases_avm2(context);
            avm2_elapsed = avm2_started.elapsed();
            Avm1::run_frame(context);
            let audio_started = Instant::now();
            AudioManager::update_sounds(context);
            if context.frame_timings_enabled {
                context.frame_timings.audio_us += elapsed_us(audio_started);
            }
            LocalConnections::update_connections(context);

            // Only run the current list of callbacks - any callbacks added during callback execution
            // will be run at the end of the *next* frame.
            for cb in std::mem::take(context.post_frame_callbacks) {
                (cb.callback)(context, cb.data);
            }
        });
        self.diagnostics.record(0, avm2_elapsed);
        if self.maintenance.in_tick {
            self.frame_breakdown.avm2_us += avm2_elapsed.as_micros().min(u64::MAX as u128) as u64;
        }
        self.needs_render = true;
        self.memory_stats_frame_counter += 1;
        if self.memory_stats_frame_counter == 1800 {
            self.memory_stats_frame_counter = 0;
            self.library_sweep_requested = true;
            if tracing::enabled!(tracing::Level::INFO) {
                let (movies, gc_objects, gc_debt, swf_bytes, shape_cpu_bytes, rejects) = {
                    let arena = self.gc_arena.borrow();
                    let (movies, swf_bytes, shape_cpu_bytes, rejects) = arena.mutate(|mc, root| {
                        let root = root.data.borrow();
                        (root.library.known_movies(mc).len(), root.library.estimated_swf_bytes(mc),
                         root.library.estimated_shape_cpu_bytes(mc),
                         root.library.eviction_reject_stats())
                    });
                    let gc_debt = arena.metrics().allocation_debt().max(0.0) as u64;
                    (movies, arena.metrics().total_gc_count(), gc_debt, swf_bytes, shape_cpu_bytes, rejects)
                };
                let process = self.ui.process_memory_stats();
                let ledger = MemoryLedger {
                    movies,
                    audio_sounds: self.audio.registered_sound_count(),
                    gc_objects,
                    gc_cycles: self.gc_cycles,
                    gc_debt,
                    movies_swept: self.movies_swept,
                    sounds_unloaded: self.sounds_unloaded,
                    process,
                    swf_bytes,
                    bitmap_cpu_bytes: crate::bitmap::bitmap_data::live_cpu_bitmap_bytes(),
                    render: self.renderer.memory_stats(),
                    audio_bytes: self.audio.memory_bytes(),
                    evicted_shapes: self.evicted_shapes,
                    evicted_bitmaps: self.evicted_bitmaps,
                    evicted_bitmap_caches: self.evicted_bitmap_caches,
                    evicted_cpu_bitmaps: crate::bitmap::bitmap_data::evicted_cpu_bitmaps(),
                    rejects,
                    shape_cpu_bytes,
                };
                tracing::info!("{}", ledger);
                if let Some(buckets) = process.and_then(|stats| stats.rust_heap_size_buckets) {
                    tracing::info!("{}", HeapSizeBuckets(buckets));
                }
                if let Some(vm) = process.and_then(|stats| stats.private_vm_breakdown) {
                    tracing::info!("{}", PrivateVmLine(vm));
                }
                if let Some(gpu) = self.renderer.gpu_live_breakdown() {
                    tracing::info!("{}", GpuLiveLine(gpu));
                }
            }
        }
        if crate::avm2::profiler::is_enabled()
            && next_profile_window(&mut self.profile_frame_counter, crate::avm2::profiler::profile_window_frames())
        {
            if let Some(summary) = crate::avm2::profiler::take_top_hotspots_summary_for_player(self.diagnostics.player_id, 20) {
                tracing::info!("AVM2 hotspots: {}", summary);
            }
        }
    }

    #[instrument(level = "debug", skip_all)]
    pub fn render(&mut self) {
        self.render_internal::<true>();
    }

    pub fn render_no_draw(&mut self) {
        self.render_internal::<false>();
    }

    fn render_internal<const DRAW_FRAME: bool>(&mut self) {
        let render_timer = Instant::now();
        let resource_frame = self.resource_frame;
        let invalidated = self.enter_arena(|_, gc_root, _| {
            gc_root.library.set_resource_frame(resource_frame);
            gc_root.stage.invalidated()
        });

        let render_event_started = Instant::now();
        if invalidated {
            self.update(|context| {
                let stage = context.stage;
                stage.broadcast_render(context);
            });
        }
        let render_event_us = elapsed_us(render_event_started);

        let mut background_color = Color::WHITE;
        let mut render_record = Duration::ZERO;
        let mut font_sweep_us = 0;

        let (cache_draws, commands) = self.enter_arena_mut(|gc_context, gc_root, this| {
            let stage = gc_root.stage;

            let mut cache_draws = vec![];
            let mut render_context = RenderContext {
                renderer: this.renderer.deref_mut(),
                commands: CommandList::new(),
                cache_draws: &mut cache_draws,
                bitmap_cache_registry: &mut gc_root.bitmap_cache_registry,
                gc_context,
                library: &mut gc_root.library,
                ui: this.ui.deref(),
                transform_stack: &mut this.transform_stack,
                is_offscreen: false,
                use_bitmap_cache: true,
                stage,
            };

            let record_started = Instant::now();
            stage.render_viewport(&mut render_context);
            render_record = record_started.elapsed();

            #[cfg(feature = "egui")]
            {
                this.debug_ui
                    .borrow_mut()
                    .draw_debug_rects(&mut render_context, gc_root.dynamic_root);
            }

            background_color =
                if stage.window_mode() != WindowMode::Transparent || stage.is_fullscreen() {
                    stage.background_color().unwrap_or(Color::WHITE)
                } else {
                    Color::from_rgba(0)
                };

            let commands = render_context.commands;

            let font_sweep_started = Instant::now();
            gc_root.library.sweep_font_caches();
            font_sweep_us = elapsed_us(font_sweep_started);

            (cache_draws, commands)
        });

        self.diagnostics.record(4, render_record);
        let submitted = if DRAW_FRAME {
            self.renderer.submit_frame(background_color, commands, cache_draws);
            true
        } else if !cache_draws.is_empty() {
            self.renderer.submit_frame(background_color, CommandList::new(), cache_draws);
            true
        } else { false };
        // The backend counters cover activity since their previous read.
        let render_breakdown = self.renderer.take_frame_breakdown();
        let submit_us = self.renderer.take_submit_cpu_us();
        if submitted {
            self.diagnostics.record(5, Duration::from_micros(submit_us));
        }

        self.needs_render = false;
        let update = std::mem::take(&mut self.frame_update_elapsed);
        let frames = std::mem::take(&mut self.frame_update_count);
        let breakdown = std::mem::take(&mut self.frame_breakdown);
        self.render_sequence = self.render_sequence.saturating_add(1);
        let render = render_timer.elapsed();
        self.diagnostics.record(6, render);
        let total = update + render;
        if total > Duration::from_millis(100) {
            let ms = |us: u64| us as f64 / 1000.0;
            tracing::warn!("Slow frame: total={:.1}ms update={:.1}ms render={:.1}ms frames={} player_id={} seq={} ticks={} upd(preload={:.1} avm2={:.1} act={:.1} pick={:.1} gc={:.1}/{} maint={:.1} sock={:.1} net={:.1} wrk={:.1} tmr={:.1} strm={:.1} aud={:.1}) rnd(ev={:.1} rec={:.1} font={:.1} draw={:.1} sub={:.1} pool={:.1} poll={:.1} tex={} up_kib={} tb={} te={} eh={} tp={} eo={} ub={} uu={} ug={}) transient_kib={}",
                total.as_secs_f64() * 1000.0, update.as_secs_f64() * 1000.0,
                render.as_secs_f64() * 1000.0, frames, self.diagnostics.player_id, self.render_sequence, breakdown.ticks,
                ms(breakdown.preload_us), ms(breakdown.avm2_us), ms(breakdown.run_actions_us),
                ms(breakdown.drag_pick_us), ms(breakdown.gc_us), breakdown.gc_steps, ms(breakdown.maint_us),
                ms(breakdown.socket_us), ms(breakdown.net_conn_us), ms(breakdown.worker_us),
                ms(breakdown.timer_us), ms(breakdown.stream_us), ms(breakdown.audio_us),
                ms(render_event_us), render_record.as_secs_f64() * 1000.0, ms(font_sweep_us),
                ms(render_breakdown.draw_commands_us), ms(submit_us), ms(render_breakdown.pool_maint_us),
                ms(render_breakdown.device_poll_us), render_breakdown.texture_creates,
                render_breakdown.upload_bytes / 1024,
                render_breakdown.tex_bmp, render_breakdown.tex_empty_miss,
                render_breakdown.tex_empty_hit, render_breakdown.tex_pool_miss,
                render_breakdown.tex_empty_oversize,
                render_breakdown.upload_bmp_bytes / 1024,
                render_breakdown.upload_upd_bytes / 1024,
                render_breakdown.upload_buf_bytes / 1024,
                render_breakdown.transient_bytes / 1024);
        }
    }

    /// The current frame of the main timeline, if available.
    /// The first frame is frame 1.
    pub fn current_frame(&self) -> Option<u16> {
        self.current_frame
    }

    pub fn audio(&self) -> &dyn AudioBackend {
        &*self.audio
    }

    pub fn audio_mut(&mut self) -> &mut dyn AudioBackend {
        &mut *self.audio
    }

    pub fn navigator(&self) -> &dyn NavigatorBackend {
        &*self.navigator
    }

    pub fn navigator_mut(&mut self) -> &mut dyn NavigatorBackend {
        &mut *self.navigator
    }

    // The frame rate of the current movie in FPS.
    pub fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    pub fn renderer(&self) -> &dyn RenderBackend {
        &*self.renderer
    }

    pub fn renderer_mut(&mut self) -> &mut dyn RenderBackend {
        &mut *self.renderer
    }

    pub fn storage(&self) -> &dyn StorageBackend {
        &*self.storage
    }

    pub fn storage_mut(&mut self) -> &mut dyn StorageBackend {
        &mut *self.storage
    }

    /// Only used by tests.
    // TODO: consider removing this?
    pub fn swap_storage(&mut self, storage: &mut Box<dyn StorageBackend>) {
        std::mem::swap(&mut self.storage, storage);
    }

    pub fn ui(&self) -> &dyn UiBackend {
        &*self.ui
    }

    pub fn ui_mut(&mut self) -> &mut dyn UiBackend {
        &mut *self.ui
    }

    pub fn run_actions(context: &mut UpdateContext<'_>) {
        let started = context.frame_timings_enabled.then(Instant::now);
        // Note that actions can queue further actions, so a while loop is necessary here.
        while let Some(action) = context.action_queue.pop_action() {
            // We don't run frame actions if the clip was removed (or scheduled to be removed) after it queued the action.
            if !action.is_unload
                && (!action.clip.movie().is_action_script_3()
                    && (action.clip.avm1_removed() || action.clip.avm1_pending_removal()))
            {
                continue;
            }

            match action.action_type {
                // DoAction/clip event code.
                ActionType::Normal { bytecode, name }
                | ActionType::Initialize { bytecode, name } => {
                    Avm1::run_stack_frame_for_action(action.clip, name, bytecode, context);
                }
                // Change the prototype of a MovieClip and run constructor events.
                ActionType::Construct {
                    constructor: Some(constructor),
                    events,
                } => {
                    let mut activation = Activation::from_nothing(
                        context,
                        ActivationIdentifier::root("[Construct]"),
                        action.clip,
                    );
                    // TODO(moulins): should this use `Object::prototype`?
                    if let Ok(prototype) = constructor.get(istr!("prototype"), &mut activation)
                        && let Some(object) = action.clip.object1()
                    {
                        object.define_value(
                            activation.gc(),
                            istr!("__proto__"),
                            prototype,
                            Attribute::DONT_ENUM | Attribute::DONT_DELETE,
                        );
                        for event in events {
                            let _ = activation.run_child_frame_for_action(
                                "[Actions]",
                                action.clip,
                                event,
                            );
                        }

                        let _ = constructor.construct_on_existing(&mut activation, object, &[]);
                    }
                }
                // Run constructor events without changing the prototype.
                ActionType::Construct {
                    constructor: None,
                    events,
                } => {
                    for event in events {
                        Avm1::run_stack_frame_for_action(
                            action.clip,
                            "[Construct]",
                            event,
                            context,
                        );
                    }
                }
                // Event handler method call (e.g. onEnterFrame).
                ActionType::Method { object, name, args } => {
                    Avm1::run_stack_frame_for_method(action.clip, object, name, &args, context);
                }

                // Event handler method call (e.g. onEnterFrame).
                ActionType::NotifyListeners {
                    listener,
                    method,
                    args,
                } => {
                    // A native function ends up resolving immediately,
                    // so this doesn't require any further execution.
                    Avm1::notify_system_listeners(action.clip, listener, method, &args, context);
                }
            }
        }
        if let Some(started) = started {
            context.frame_timings.run_actions_us += elapsed_us(started);
        }
    }

    /// Runs the closure `f` with an `UpdateContext`.
    /// This takes cares of populating the `UpdateContext` struct, avoiding borrow issues.
    pub fn mutate_with_update_context<F, R>(&mut self, f: F) -> R
    where
        F: for<'gc> FnOnce(&mut UpdateContext<'gc>) -> R,
    {
        self.enter_arena_mut(|gc_context, gc_root, this| {
            #[allow(unused_variables)]
            let (
                stage,
                root_swf,
                library,
                action_queue,
                interner,
                avm1,
                avm2,
                drag_object,
                load_manager,
                avm1_shared_objects,
                avm2_shared_objects,
                unbound_text_fields,
                timers,
                current_context_menu,
                external_interface,
                audio_manager,
                stream_manager,
                sockets,
                net_connections,
                local_connections,
                orphan_manager,
                post_frame_callbacks,
                mouse_data,
                dynamic_root,
            ) = gc_root.update_context_params();

            let mut update_context = UpdateContext {
                player_version: this.player_version,
                player_mode: this.player_mode,
                allow_networking: this.allow_networking,
                root_swf,
                library,
                rng: &mut this.rng,
                renderer: this.renderer.deref_mut(),
                audio: this.audio.deref_mut(),
                navigator: this.navigator.deref_mut(),
                ui: this.ui.deref_mut(),
                action_queue,
                gc_context,
                strings: StringContext::from_parts(gc_context, interner),
                stage,
                mouse_data,
                input: &this.input,
                mouse_position: &this.mouse_position,
                drag_object,
                player: this.self_reference.clone(),
                load_manager,
                system: &mut this.system,
                page_url: &mut this.page_url,
                instance_counter: &mut this.instance_counter,
                storage: this.storage.deref_mut(),
                log: this.log.deref_mut(),
                video: this.video.deref_mut(),
                locale: this.locale.deref_mut(),
                avm1_shared_objects,
                avm2_shared_objects,
                unbound_text_fields,
                timers,
                current_context_menu,
                needs_render: &mut this.needs_render,
                avm1,
                avm2,
                external_interface,
                start_time: this.start_time,
                update_start: Instant::now(),
                max_execution_duration: this.max_execution_duration,
                focus_tracker: stage.focus_tracker(),
                times_get_time_called: 0,
                time_offset: &mut this.time_offset,
                audio_manager,
                frame_rate: &mut this.frame_rate,
                forced_frame_rate: this.forced_frame_rate,
                actions_since_timeout_check: &mut this.actions_since_timeout_check,
                frame_phase: &mut this.frame_phase,
                stub_tracker: &mut this.stub_tracker,
                stream_manager,
                sockets,
                net_connections,
                local_connections,
                orphan_manager,
                dynamic_root,
                post_frame_callbacks,
                notification_sender: this.notification_sender.as_ref(),
                frame_script_cleanup_queue: VecDeque::new(),
                frame_work: Default::default(),
                frame_timings: &mut this.frame_breakdown,
                frame_timings_enabled: this.maintenance.in_tick,
            };

            let prev_frame_rate = *update_context.frame_rate;

            let ret = f(&mut update_context);

            // If we changed the framerate, let the audio handler now.
            if *update_context.frame_rate != prev_frame_rate {
                update_context
                    .audio
                    .set_frame_rate(*update_context.frame_rate);
            }

            this.current_frame = update_context
                .stage
                .root_clip()
                .and_then(|root| root.as_movie_clip())
                .map(|clip| clip.current_frame());
            ret
        })
    }

    #[cfg(feature = "egui")]
    pub fn show_debug_ui(&mut self, egui_ctx: &egui::Context, movie_offset: f64) {
        // To allow using `mutate_with_update_context` and passing the context inside the debug ui,
        // we avoid borrowing directly from self here.
        // This method should only be called once and it will panic if it tries to recursively render.
        let debug_ui = self.debug_ui.clone();
        let mut debug_ui = debug_ui.borrow_mut();
        self.mutate_with_update_context(|context| {
            debug_ui.show(egui_ctx, context, movie_offset);
        });
    }

    #[cfg(feature = "egui")]
    pub fn debug_ui(&mut self) -> core::cell::RefMut<'_, crate::debug_ui::DebugUi> {
        self.debug_ui.borrow_mut()
    }

    /// Update the current state of the player.
    ///
    /// The given function will be called with the current stage root, current
    /// mouse hover node, AVM, and an update context.
    ///
    /// This particular function runs necessary post-update bookkeeping, such
    /// as executing any actions queued on the update context, keeping the
    /// hover state up to date, and running garbage collection.
    pub fn update<F, R>(&mut self, func: F) -> R
    where
        F: for<'gc> FnOnce(&mut UpdateContext<'gc>) -> R,
    {
        crate::bitmap::bitmap_data::note_cpu_bitmap_frame();
        let rval = self.mutate_with_update_context(|context| {
            let rval = func(context);

            Self::run_actions(context);

            rval
        });

        // Update mouse state (check for new hovered button, etc.)
        let started = Instant::now();
        self.mutate_with_update_context(|context| {
            Self::update_drag(context);
        });
        self.update_mouse_state(EnumSet::empty(), false, &mut false);
        if self.maintenance.in_tick {
            self.frame_breakdown.drag_pick_us += elapsed_us(started);
        }

        self.maintenance.refresh_idle();
        self.run_incremental_gc();
        self.run_maintenance_step();

        rval
    }

    fn sample_gc_pressure(&mut self) {
        if self.pressure_sample_time.elapsed() < Duration::from_secs(1) { return; }
        self.pressure_sample_time = Instant::now();
        let objects = self.gc_arena.borrow().metrics().total_gc_count();
        // Per-second probe: pressure sampling only needs the private byte count.
        // The full stats walk (every committed region on Windows) is reserved for
        // the 1800-frame memory ledger line.
        let private = self.ui.process_memory_bytes().map(|(private_bytes, _)| private_bytes);
        let growing = self.pressure_sampled && (objects > self.pressure_last_objects
            || matches!((private, self.pressure_last_private), (Some(now), Some(before)) if now > before));
        self.gc_pressure = self.gc_pressure.update(objects, private);
        self.pressure_last_objects = objects;
        self.pressure_last_private = private;
        self.pressure_sampled = true;
        if self.gc_pressure == GcPressure::High && growing
            && self.last_pressure_gc.map_or(true, |t| t.elapsed() >= Duration::from_secs(5)) {
            let arena = self.gc_arena.borrow();
            if arena.collection_phase() == gc_arena::arena::CollectionPhase::Sleeping {
                let metrics = arena.metrics();
                let target = objects.max(256) as f64 * 2.0;
                metrics.adjust_debt((target - metrics.allocation_debt()).max(0.0));
                self.last_pressure_gc = Some(Instant::now());
            }
        }
    }

    fn run_incremental_gc(&mut self) {
        self.sample_gc_pressure();
        while self.maintenance.can_gc() {
            let (has_work, debt) = {
                let arena = self.gc_arena.borrow();
                let metrics = arena.metrics();
                let debt = metrics.allocation_debt();
                (debt > 0.0
                    || (metrics.total_gc_count() == 0
                        && arena.collection_phase() == gc_arena::arena::CollectionPhase::Sweeping),
                    debt)
            };
            if !has_work { break; }
            let started = Instant::now();
            let (finished, progressed) = collect_gc_step(
                &mut self.gc_arena.borrow_mut(), gc_step_debt_limit(self.gc_pressure, debt),
            );
            let elapsed = started.elapsed();
            self.maintenance.gc_used += elapsed;
            self.maintenance.gc_steps += 1;
            if self.maintenance.in_tick {
                self.frame_breakdown.gc_us += elapsed.as_micros().min(u64::MAX as u128) as u64;
                self.frame_breakdown.gc_steps += 1;
            }
            self.diagnostics.record(1, elapsed);
            if finished {
                self.gc_cycles = self.gc_cycles.saturating_add(1);
                self.library_sweep_requested = true;
            }
            if finished || !progressed { break; }
        }
    }

    fn run_maintenance_step(&mut self) {
        if !self.maintenance.can_maintain() { return; }
        // Rotate even when an earlier slice overshoots its soft budget.
        let stage = self.maintenance_next;
        self.maintenance_next = (self.maintenance_next + 1) % 3;
        let started = Instant::now();
        let diagnostic_stage = match stage {
            0 => {
                self.mutate_with_update_context(|context| {
                    context.avm2.sweep_weak_dictionaries_step(context.gc_context, 1, 32);
                });
                2
            }
            1 => {
                let max_libraries = if self.library_sweep_requested { 8 } else { 4 };
                let (movies, sounds) = self.enter_arena_mut(|mc, root, player| {
                    root.library.sweep_dead_libraries_step(mc, player.audio.as_mut(), max_libraries, 8, 8)
                });
                self.movies_swept = self.movies_swept.saturating_add(movies as u64);
                self.sounds_unloaded = self.sounds_unloaded.saturating_add(sounds as u64);
                self.library_sweep_requested = false;
                3
            }
            _ => {
                let over_budget = self.renderer.memory_stats().is_some_and(|stats| {
                    stats.active_bitmap_bytes.unwrap_or(0).saturating_add(stats.active_shape_bytes.unwrap_or(0)) > self.bitmap_budget_bytes
                });
                let under_pressure = over_budget || self.gc_pressure == GcPressure::High;
                let cold_frames = if under_pressure { self.cold_resource_frames.min(600) } else { self.cold_resource_frames };
                // cacheAsBitmap textures use their own conservative window
                // (3600 frames idle normally, 1800 under pressure), never the
                // 600-frame pressure window above.
                let bitmap_cache_cold_frames = cold_bitmap_cache_frames(self.cold_resource_frames, under_pressure);
                // Under pressure scan four times as many cold resources per step.
                // The library advances its graphic and bitmap channels
                // independently, so cold bitmaps are no longer stuck behind
                // the shape pass (or vice versa).
                let max_items = if under_pressure { 64 } else { 16 };
                let bitmap_cache_max_items = if under_pressure { 16 } else { 8 };
                let frame = self.resource_frame;
                let background_memory_mode = self.background_memory_mode;
                let (shapes, bitmaps, evicted_caches) = self.enter_arena_mut(|mc, root, _player| {
                    let (shapes, bitmaps) = root
                        .library
                        .evict_cold_resources_step(mc, frame, cold_frames, max_items, under_pressure);
                    // Cold cacheAsBitmap textures: rotate through the weak
                    // registry under the conservative window above and a
                    // small per-step cap (bounded by the queue length, so a
                    // short queue is never rescanned within one step). An
                    // evicted cache is deregistered (tracked = false) and
                    // drops out of the registry; the next render that
                    // rebuilds its texture re-registers it. Only Keep
                    // entries are requeued.
                    let mut evicted_caches = 0u64;
                    if bitmap_cache_cold_frames > 0 {
                        let min_frame = crate::bitmap::bitmap_data::cpu_bitmap_frame()
                            .saturating_sub(bitmap_cache_cold_frames);
                        let scan_cap = bitmap_cache_max_items.min(root.bitmap_cache_registry.len());
                        for _ in 0..scan_cap {
                            let Some(weak) = root.bitmap_cache_registry.pop_front() else {
                                break;
                            };
                            let Some(base) = weak.upgrade(mc) else {
                                continue;
                            };
                            let mut result = if background_memory_mode {
                                base.evict_background_invisible_bitmap_cache(mc)
                            } else {
                                crate::display_object::BitmapCacheEvictResult::Keep
                            };
                            if result == crate::display_object::BitmapCacheEvictResult::Keep {
                                result = base.evict_cold_bitmap_cache(mc, min_frame);
                            }
                            match result {
                                crate::display_object::BitmapCacheEvictResult::NoCache => {}
                                crate::display_object::BitmapCacheEvictResult::Keep => {
                                    root.bitmap_cache_registry.push_back(weak)
                                }
                                crate::display_object::BitmapCacheEvictResult::Evicted => {
                                    evicted_caches += 1;
                                }
                            }
                        }
                    }
                    (shapes, bitmaps, evicted_caches)
                });
                self.evicted_shapes = self.evicted_shapes.saturating_add(shapes as u64);
                self.evicted_bitmaps = self.evicted_bitmaps.saturating_add(bitmaps as u64);
                self.evicted_bitmap_caches = self.evicted_bitmap_caches.saturating_add(evicted_caches);
                3
            }
        };
        let elapsed = started.elapsed();
        self.maintenance.maintenance_used += elapsed;
        if self.maintenance.in_tick {
            self.frame_breakdown.maint_us += elapsed.as_micros().min(u64::MAX as u128) as u64;
        }
        self.diagnostics.record(diagnostic_stage, elapsed);
    }

    pub fn flush_shared_objects(&mut self) {
        self.update(|context| {
            if let Some(mut avm1_activation) =
                Activation::try_from_stub(context, ActivationIdentifier::root("[Flush]"))
            {
                for so in avm1_activation.context.avm1_shared_objects.clone().values() {
                    if let Err(e) =
                        crate::avm1::globals::shared_object::flush(&mut avm1_activation, *so, &[])
                    {
                        tracing::error!("Error flushing AVM1 shared object `{:?}`: {:?}", so, e);
                    }
                }
            }

            let mut avm2_activation = Avm2Activation::from_nothing(context);
            for so in avm2_activation.context.avm2_shared_objects.clone().values() {
                if crate::avm2::globals::flash::net::shared_object::flush_impl(
                    &mut avm2_activation,
                    *so,
                    0,
                )
                .is_err()
                {
                    tracing::error!("Error flushing AVM2 shared object");
                }
            }
        });
    }

    /// Update all AVM-based timers (such as created via setInterval).
    /// Returns the approximate amount of time until the next timer tick.
    pub fn update_timers(&mut self, dt: FloatDuration) {
        self.time_til_next_timer =
            self.mutate_with_update_context(|context| Timers::update_timers(context, dt));
    }

    /// Update connected Sockets.
    pub fn update_sockets(&mut self) {
        self.mutate_with_update_context(|context| {
            Sockets::update_sockets(context);
        });
    }

    /// Apply worker state changes and dispatch their `workerState` events.
    pub fn update_workers(&mut self) {
        self.update(|context| {
            Avm2::update_pending_workers(context);
        });
    }

    /// Update connected NetConnections.
    pub fn update_net_connections(&mut self) {
        self.mutate_with_update_context(|context| {
            NetConnections::update_connections(context);
        })
    }

    /// Returns whether this player consumes mouse wheel events.
    /// Used by web to prevent scrolling.
    pub fn should_prevent_scrolling(&mut self) -> bool {
        self.mutate_with_update_context(|context| context.avm1.has_mouse_listener())
    }

    pub fn set_external_interface_provider(
        &mut self,
        provider: Option<Box<dyn ExternalInterfaceProvider>>,
    ) {
        self.mutate_with_update_context(|context| {
            context.external_interface.set_provider(provider)
        });
    }

    pub fn call_internal_interface(
        &mut self,
        name: &str,
        args: impl IntoIterator<Item = ExternalValue>,
    ) -> ExternalValue {
        self.mutate_with_update_context(|context| {
            if let Some(callback) = context.external_interface.get_callback(name) {
                callback.call(context, name, args)
            } else {
                tracing::warn!("Calling unknown internal interface: {}", name);
                ExternalValue::Null
            }
        })
    }

    pub fn spoofed_url(&self) -> Option<&str> {
        self.spoofed_url.as_deref()
    }

    pub fn compatibility_rules(&self) -> &CompatibilityRules {
        &self.compatibility_rules
    }

    pub fn log_backend(&self) -> &dyn LogBackend {
        &*self.log
    }

    pub fn max_execution_duration(&self) -> Duration {
        self.max_execution_duration
    }

    pub fn set_max_execution_duration(&mut self, max_execution_duration: Duration) {
        self.max_execution_duration = max_execution_duration
    }

    pub fn callstack(&self) -> StaticCallstack {
        StaticCallstack {
            arena: Rc::downgrade(&self.gc_arena),
        }
    }

    /// Eagerly load any device fonts.
    /// It's preferable to use [UiBackend::load_device_font] for lazy font loading,
    /// but this is for situations where you don't know the names of the fonts you're going to register.
    pub fn register_device_font(&mut self, definition: FontDefinition<'_>) {
        self.mutate_with_update_context(|context| {
            context
                .library
                .register_device_font(context.gc(), context.renderer, definition);
        });
    }

    pub fn set_default_font(&mut self, font: DefaultFont, names: Vec<String>) {
        self.mutate_with_update_context(|context| {
            context.library.set_default_font(font, names);
        });
    }

    pub fn fetch(
        &self,
        mut request: Request,
        fetch_reason: FetchReason,
    ) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        match self.compatibility_rules.block_or_rewrite_swf_url(
            request.url().into(),
            UrlRewriteStage::BeforeRequest,
            fetch_reason,
        ) {
            Ok(Some(new_url)) => request.set_url(new_url),
            Ok(None) => {}
            Err(error) => return Box::pin(async move { Err(error) }),
        }

        let self_reference = self.self_reference.clone();
        let fetch = self.navigator.fetch(request);
        Box::pin(async move {
            let response = fetch.await;

            let Ok(mut response) = response else {
                return response;
            };

            let Some(player) = self_reference.upgrade() else {
                return Ok(response);
            };

            let new_url = player
                .lock()
                .unwrap()
                .compatibility_rules
                .block_or_rewrite_swf_url(
                    response.url(),
                    UrlRewriteStage::AfterResponse,
                    fetch_reason,
                )?;
            if let Some(new_url) = new_url {
                response.set_url(new_url);
            }

            Ok(response)
        })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.flush_shared_objects();
    }
}

/// Player factory, which can be used to configure the aspects of a Ruffle player.
pub struct PlayerBuilder {
    movie: Option<SwfMovieData>,

    // Backends
    audio: Option<Box<dyn AudioBackend>>,
    log: Option<Box<dyn LogBackend>>,
    navigator: Option<Box<dyn NavigatorBackend>>,
    renderer: Option<Box<dyn RenderBackend>>,
    storage: Option<Box<dyn StorageBackend>>,
    ui: Option<Box<dyn UiBackend>>,
    video: Option<Box<dyn VideoBackend>>,
    locale: Option<Box<dyn LocaleBackend>>,

    // Notifications
    notification_sender: Option<Sender<PlayerNotification>>,

    // Misc. player configuration
    autoplay: bool,
    align: StageAlign,
    forced_align: bool,
    scale_mode: StageScaleMode,
    forced_scale_mode: bool,
    allow_fullscreen: bool,
    fullscreen: bool,
    letterbox: Letterbox,
    max_execution_duration: Duration,
    viewport_width: u32,
    viewport_height: u32,
    viewport_scale_factor: f64,
    load_behavior: LoadBehavior,
    spoofed_url: Option<String>,
    allow_networking: NetworkingAccessMode,
    compatibility_rules: CompatibilityRules,
    gamepad_button_mapping: HashMap<GamepadButton, KeyCode>,
    player_version: Option<u8>,
    player_runtime: PlayerRuntime,
    player_mode: PlayerMode,
    quality: StageQuality,
    page_url: Option<String>,
    frame_rate: Option<f64>,
    external_interface_provider: Option<Box<dyn ExternalInterfaceProvider>>,
    fs_command_provider: Box<dyn FsCommandProvider>,
    #[cfg(feature = "known_stubs")]
    stub_report_output: Option<std::path::PathBuf>,
    avm2_early_binding_enabled: bool,
    avm2_dse_enabled: bool,
    #[cfg(feature = "default_font")]
    default_font: bool,
}

impl PlayerBuilder {
    /// Generates the base configuration for creating a player.
    ///
    /// All settings will be at their defaults, and "null" backends will be used. The settings
    /// can be changed by chaining the configuration methods.
    #[inline]
    pub fn new() -> Self {
        Self {
            movie: None,

            audio: None,
            log: None,
            navigator: None,
            renderer: None,
            storage: None,
            ui: None,
            video: None,
            locale: None,

            notification_sender: None,

            autoplay: false,
            align: StageAlign::default(),
            forced_align: false,
            scale_mode: StageScaleMode::default(),
            forced_scale_mode: false,
            allow_fullscreen: true,
            fullscreen: false,
            // Disable script timeout in debug builds by default.
            letterbox: Letterbox::Fullscreen,
            max_execution_duration: Duration::from_secs(if cfg!(debug_assertions) {
                u64::MAX
            } else {
                15
            }),
            viewport_width: 550,
            viewport_height: 400,
            viewport_scale_factor: 1.0,
            load_behavior: LoadBehavior::Streaming,
            spoofed_url: None,
            allow_networking: NetworkingAccessMode::All,
            compatibility_rules: CompatibilityRules::default(),
            gamepad_button_mapping: HashMap::new(),
            player_version: None,
            player_runtime: PlayerRuntime::default(),
            player_mode: PlayerMode::default(),
            quality: StageQuality::High,
            page_url: None,
            frame_rate: None,
            external_interface_provider: None,
            fs_command_provider: Box::new(NullFsCommandProvider),
            #[cfg(feature = "known_stubs")]
            stub_report_output: None,
            avm2_early_binding_enabled: true,
            avm2_dse_enabled: true,
            #[cfg(feature = "default_font")]
            default_font: true,
        }
    }

    /// Configures the player to play an already-loaded movie.
    #[inline]
    pub fn with_movie(mut self, movie: SwfMovieData) -> Self {
        self.movie = Some(movie);
        self
    }

    /// Sets the audio backend of the player.
    #[inline]
    pub fn with_audio(mut self, audio: impl 'static + AudioBackend) -> Self {
        self.audio = Some(Box::new(audio));
        self
    }

    /// Sets the audio backend of the player.
    #[inline]
    pub fn with_boxed_audio(mut self, audio: Box<dyn AudioBackend>) -> Self {
        self.audio = Some(audio);
        self
    }

    /// Sets the logging backend of the player.
    #[inline]
    pub fn with_log(mut self, log: impl 'static + LogBackend) -> Self {
        self.log = Some(Box::new(log));
        self
    }

    /// Sets the navigator backend of the player.
    #[inline]
    pub fn with_navigator(mut self, navigator: impl 'static + NavigatorBackend) -> Self {
        self.navigator = Some(Box::new(navigator));
        self
    }

    /// Sets the rendering backend of the player.
    #[inline]
    pub fn with_renderer(mut self, renderer: impl 'static + RenderBackend) -> Self {
        self.renderer = Some(Box::new(renderer));
        self
    }

    /// Sets the rendering backend of the player.
    #[inline]
    pub fn with_boxed_renderer(mut self, renderer: Box<dyn RenderBackend>) -> Self {
        self.renderer = Some(renderer);
        self
    }

    /// Sets the storage backend of the player.
    #[inline]
    pub fn with_storage(mut self, storage: Box<dyn StorageBackend>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Sets the UI backend of the player.
    #[inline]
    pub fn with_ui(mut self, ui: impl 'static + UiBackend) -> Self {
        self.ui = Some(Box::new(ui));
        self
    }

    /// Sets the video backend of the player.
    #[inline]
    pub fn with_video(mut self, video: impl 'static + VideoBackend) -> Self {
        self.video = Some(Box::new(video));
        self
    }

    /// Sets the locale backend of the player.
    #[inline]
    pub fn with_locale(mut self, locale: impl 'static + LocaleBackend) -> Self {
        self.locale = Some(Box::new(locale));
        self
    }

    /// Sets the channel for player notifications.
    #[inline]
    pub fn with_notification_sender(mut self, sender: Sender<PlayerNotification>) -> Self {
        self.notification_sender = Some(sender);
        self
    }

    /// Sets the stage scale mode and optionally prevents movies from changing it.
    #[inline]
    pub fn with_align(mut self, align: StageAlign, force: bool) -> Self {
        self.align = align;
        self.forced_align = force;
        self
    }

    /// Sets whether the movie will start playing immediately upon load.
    #[inline]
    pub fn with_autoplay(mut self, autoplay: bool) -> Self {
        self.autoplay = autoplay;
        self
    }

    /// Sets the letterbox setting for the player.
    #[inline]
    pub fn with_letterbox(mut self, letterbox: Letterbox) -> Self {
        self.letterbox = letterbox;
        self
    }

    /// Sets the maximum execution time of ActionScript code.
    #[inline]
    pub fn with_max_execution_duration(mut self, duration: Duration) -> Self {
        self.max_execution_duration = duration;
        self
    }

    /// Sets the dimensions of the stage.
    #[inline]
    pub fn with_viewport_dimensions(
        mut self,
        width: u32,
        height: u32,
        dpi_scale_factor: f64,
    ) -> Self {
        self.viewport_width = width;
        self.viewport_height = height;
        self.viewport_scale_factor = dpi_scale_factor;
        self
    }

    /// Sets the stage scale mode and optionally prevents movies from changing it.
    #[inline]
    pub fn with_scale_mode(mut self, scale: StageScaleMode, force: bool) -> Self {
        self.scale_mode = scale;
        self.forced_scale_mode = force;
        self
    }

    /// Sets whether the stage is fullscreen.
    pub fn with_fullscreen(mut self, fullscreen: bool) -> Self {
        self.fullscreen = fullscreen;
        self
    }

    /// Sets the default stage quality
    pub fn with_quality(mut self, quality: StageQuality) -> Self {
        self.quality = quality;
        self
    }

    /// Configures how the root movie should be loaded.
    pub fn with_load_behavior(mut self, load_behavior: LoadBehavior) -> Self {
        self.load_behavior = load_behavior;
        self
    }

    /// Sets the root SWF URL provided to ActionScript.
    pub fn with_spoofed_url(mut self, url: Option<String>) -> Self {
        self.spoofed_url = url;
        self
    }

    pub fn with_allow_networking(mut self, allow_networking: NetworkingAccessMode) -> Self {
        self.allow_networking = allow_networking;
        self
    }

    /// Sets the compatibility rules to use with this movie.
    pub fn with_compatibility_rules(mut self, compatibility_rules: CompatibilityRules) -> Self {
        self.compatibility_rules = compatibility_rules;
        self
    }

    /// Configures the target player version.
    pub fn with_player_version(mut self, version: Option<u8>) -> Self {
        self.player_version = version;
        self
    }

    /// Configures the player runtime (default is `PlayerRuntime::FlashPlayer`)
    pub fn with_player_runtime(mut self, runtime: PlayerRuntime) -> Self {
        self.player_runtime = runtime;
        self
    }

    /// Configures the player mode (default is `PlayerMode::Release`)
    pub fn with_player_mode(mut self, mode: PlayerMode) -> Self {
        self.player_mode = mode;
        self
    }

    // Configure the embedding page's URL (if applicable)
    pub fn with_page_url(mut self, page_url: Option<String>) -> Self {
        self.page_url = page_url;
        self
    }

    /// Sets and locks the player's frame rate. If None is provided, this has no effect.
    pub fn with_frame_rate(mut self, frame_rate: Option<f64>) -> Self {
        self.frame_rate = frame_rate;
        self
    }

    /// Adds an External Interface provider for movies to communicate with
    pub fn with_external_interface(mut self, provider: Box<dyn ExternalInterfaceProvider>) -> Self {
        self.external_interface_provider = Some(provider);
        self
    }

    /// Adds an FSCommand implementation for movies to communicate with
    pub fn with_fs_commands(mut self, provider: Box<dyn FsCommandProvider>) -> Self {
        self.fs_command_provider = provider;
        self
    }

    pub fn with_gamepad_button_mapping(mut self, mapping: HashMap<GamepadButton, KeyCode>) -> Self {
        self.gamepad_button_mapping = mapping;
        self
    }

    #[cfg(feature = "known_stubs")]
    /// Sets the output path for the stub report. When set, the player
    /// will write the report to this path and exit the process.
    pub fn with_stub_report_output(mut self, output: std::path::PathBuf) -> Self {
        self.stub_report_output = Some(output);
        self
    }

    pub fn with_avm2_early_binding_enabled(mut self, value: bool) -> Self {
        self.avm2_early_binding_enabled = value;
        self
    }

    pub fn with_avm2_dse_enabled(mut self, value: bool) -> Self {
        self.avm2_dse_enabled = value;
        self
    }

    #[cfg(feature = "default_font")]
    pub fn with_default_font(mut self, value: bool) -> Self {
        self.default_font = value;
        self
    }

    fn create_gc_root<'gc>(
        gc_context: &'gc Mutation<'gc>,
        player_version: u8,
        player_runtime: PlayerRuntime,
        fullscreen: bool,
        external_interface_provider: Option<Box<dyn ExternalInterfaceProvider>>,
        fs_command_provider: Box<dyn FsCommandProvider>,
    ) -> GcRoot<'gc> {
        let mut interner = AvmStringInterner::new(gc_context);
        let (avm1, avm2) = {
            // SAFETY: Extending this borrow to `'gc` is sound, as the result of this
            // block implements `Collect`, preventing any `&'gc _` outliving it.
            let interner: &'gc mut _ = unsafe { &mut *(&mut interner as *mut _) };
            let mut init = StringContext::from_parts(gc_context, interner);
            (
                Avm1::new(&mut init, player_version),
                Avm2::new(&mut init, player_version, player_runtime),
            )
        };

        let fake_movie = SwfMovie::new(gc_context, SwfMovieData::empty(player_version, None));

        let data = GcRootData {
            audio_manager: AudioManager::new(),
            action_queue: ActionQueue::new(),
            avm1,
            avm2,
            interner,
            current_context_menu: None,
            drag_object: None,
            external_interface: ExternalInterface::new(
                external_interface_provider,
                fs_command_provider,
            ),
            library: Library::empty(),
            load_manager: LoadManager::new(),
            mouse_data: MouseData {
                custom_cursors: FnvHashSet::default(),
                current_custom_cursor: None,
                hovered: None,
                pressed: None,
                right_pressed: None,
                middle_pressed: None,
                forced_cursor: None,
                updating_drop_target: false,
            },
            avm1_shared_objects: HashMap::new(),
            avm2_shared_objects: HashMap::new(),
            stage: Stage::empty(gc_context, fullscreen, fake_movie),
            root_swf: fake_movie,
            timers: Timers::new(),
            unbound_text_fields: Vec::new(),
            stream_manager: StreamManager::new(),
            sockets: Sockets::empty(),
            net_connections: NetConnections::default(),
            local_connections: LocalConnections::empty(),
            orphan_manager: OrphanManager::default(),
            dynamic_root: DynamicRootSet::new(gc_context),
            post_frame_callbacks: Vec::new(),
            bitmap_cache_registry: VecDeque::new(),
        };

        GcRoot {
            avm2_callstack: data.avm2.call_stack(),
            data: GcRefLock::new(gc_context, data.into()),
        }
    }

    /// Builds the player, wiring up the backends and configuring the specified settings.
    pub fn build(self) -> Arc<Mutex<Player>> {
        use crate::backend::*;
        use ruffle_video::null;
        let audio = self
            .audio
            .unwrap_or_else(|| Box::new(audio::NullAudioBackend::new()));
        let log = self
            .log
            .unwrap_or_else(|| Box::new(log::NullLogBackend::new()));
        let navigator = self
            .navigator
            .unwrap_or_else(|| Box::new(navigator::NullNavigatorBackend::new()));
        let renderer = self.renderer.unwrap_or_else(|| {
            Box::new(NullRenderer::new(ViewportDimensions {
                width: self.viewport_width,
                height: self.viewport_height,
                scale_factor: self.viewport_scale_factor,
            }))
        });
        let storage = self
            .storage
            .unwrap_or_else(|| Box::new(storage::MemoryStorageBackend::new()));
        let ui = self
            .ui
            .unwrap_or_else(|| Box::new(ui::NullUiBackend::new()));
        let video = self
            .video
            .unwrap_or_else(|| Box::new(null::NullVideoBackend::new()));
        let locale = self
            .locale
            .unwrap_or_else(|| Box::new(locale::DefaultLocaleBackend::new()));

        let player_version = self.player_version.unwrap_or(DEFAULT_PLAYER_VERSION);
        let language = ui.language();

        // Instantiate the player.
        let frame_rate = self.frame_rate.unwrap_or(12.0);
        let forced_frame_rate = self.frame_rate.is_some();
        let player = Arc::new_cyclic(|self_ref| {
            Mutex::new(Player {
                // Backends
                audio,
                log,
                navigator,
                renderer,
                storage,
                ui,
                video,
                locale,

                // SWF info
                current_frame: None,

                // Timing
                frame_rate,
                forced_frame_rate,
                frame_phase: Default::default(),
                frame_accumulator: FloatDuration::ZERO,
                recent_run_frame_timings: VecDeque::with_capacity(10),
                frame_update_elapsed: Duration::ZERO,
                frame_update_count: 0,
                frame_breakdown: SlowFrameBreakdown::default(),
                render_sequence: 0,
                profile_frame_counter: 0,
                diagnostics: FrameDiagnostics::new(),
                maintenance: MaintenanceBudget::new(gc_budget_from_env()),
                gc_pressure: GcPressure::Normal,
                pressure_sample_time: Instant::now(),
                pressure_last_objects: 0,
                pressure_last_private: None,
                pressure_sampled: false,
                last_pressure_gc: None,
                maintenance_next: 0,
                library_sweep_requested: false,
                background_memory_mode: false,
                resource_frame: 0,
                bitmap_budget_bytes: positive_u64_env("MOLEHERO_BITMAP_BUDGET_MB", 192).saturating_mul(1024 * 1024),
                cold_resource_frames: positive_u64_env("MOLEHERO_COLD_RESOURCE_FRAMES", 1800),
                evicted_shapes: 0,
                evicted_bitmaps: 0,
                evicted_bitmap_caches: 0,
                memory_stats_frame_counter: 0,
                gc_cycles: 0,
                movies_swept: 0,
                sounds_unloaded: 0,
                start_time: Instant::now(),
                time_offset: 0,
                time_til_next_timer: None,
                max_execution_duration: self.max_execution_duration,
                actions_since_timeout_check: 0,

                // Input
                input: InputManager::new(self.gamepad_button_mapping),
                mouse_in_stage: true,
                mouse_position: Point::ZERO,
                mouse_cursor: MouseCursor::Arrow,
                mouse_cursor_needs_check: false,

                // Misc. state
                // TODO: AVM1 and AVM2 use separate RNGs (though algorithm is same), so this is technically incorrect.
                // See: https://github.com/ruffle-rs/ruffle/issues/20244
                rng: AvmRng::default(),
                system: SystemProperties::new(language),
                page_url: self.page_url.clone(),
                transform_stack: TransformStack::new(),
                instance_counter: 0,
                player_version,
                player_runtime: self.player_runtime,
                player_mode: self.player_mode,
                run_state: if self.autoplay {
                    RunState::Playing
                } else {
                    RunState::Suspended
                },
                needs_render: true,
                self_reference: self_ref.clone(),
                load_behavior: self.load_behavior,
                spoofed_url: self.spoofed_url.clone(),
                allow_networking: self.allow_networking,
                compatibility_rules: self.compatibility_rules.clone(),
                stub_tracker: StubCollection::new(),
                notification_sender: self.notification_sender,
                #[cfg(feature = "egui")]
                debug_ui: Default::default(),

                // GC data
                gc_arena: Rc::new(RefCell::new(GcArena::new(|gc_context| {
                    Self::create_gc_root(
                        gc_context,
                        player_version,
                        self.player_runtime,
                        self.fullscreen,
                        self.external_interface_provider,
                        self.fs_command_provider,
                    )
                }))),
            })
        });

        // Finalize configuration and load the movie.
        let mut player_lock = player.lock().unwrap();

        #[cfg(feature = "default_font")]
        if self.default_font {
            use crate::font::FontFileData;
            use flate2::read::DeflateDecoder;
            use std::io::Read;

            let mut data = Vec::new();
            let mut decoder = DeflateDecoder::new(FALLBACK_DEVICE_FONT);
            decoder
                .read_to_end(&mut data)
                .expect("default font decompression must succeed");

            player_lock.register_device_font(FontDefinition::FontFile {
                name: "Noto Sans".into(),
                is_bold: false,
                is_italic: false,
                data: FontFileData::new(data),
                index: 0,
            });

            player_lock.set_default_font(DefaultFont::Sans, vec!["Noto Sans".to_string()]);
            player_lock.set_default_font(DefaultFont::Serif, vec!["Noto Sans".to_string()]);
            player_lock.set_default_font(DefaultFont::Typewriter, vec!["Noto Sans".to_string()]);
            player_lock.set_default_font(
                DefaultFont::JapaneseGothicMono,
                vec!["Noto Sans".to_string()],
            );
            player_lock
                .set_default_font(DefaultFont::JapaneseGothic, vec!["Noto Sans".to_string()]);
            player_lock
                .set_default_font(DefaultFont::JapaneseMincho, vec!["Noto Sans".to_string()]);
        }

        player_lock.mutate_with_update_context(|context| {
            if !self.avm2_early_binding_enabled {
                tracing::warn!(
                    "AVM2 early binding optimizations disabled, some bytecode may behave incorrectly"
                );
            }

            context
                .avm2
                .set_optimizer_settings(OptimizerSettings {
                    early_binding_enabled: self.avm2_early_binding_enabled,
                    dse_enabled: self.avm2_dse_enabled,
                });

            Avm1::load_player_globals(context);
            Avm2::load_player_globals(context);

            let stage = context.stage;
            stage.set_align(context, self.align);
            stage.set_forced_align(self.forced_align);
            stage.set_scale_mode(context, self.scale_mode, false);
            stage.set_forced_scale_mode(self.forced_scale_mode);
            stage.set_allow_fullscreen(self.allow_fullscreen);
            stage.post_instantiation(context, None, Instantiator::Movie, false);
            stage.build_matrices(context);
            #[cfg(feature = "known_stubs")]
            if let Some(stub_path) = self.stub_report_output {
                crate::avm2::specification::capture_specification(context, &stub_path);
            }
        });
        player_lock.audio.set_frame_rate(frame_rate);
        player_lock.set_letterbox(self.letterbox);
        player_lock.set_quality(self.quality);
        player_lock.set_viewport_dimensions(ViewportDimensions {
            width: self.viewport_width,
            height: self.viewport_height,
            scale_factor: self.viewport_scale_factor,
        });
        if let Some(mut movie) = self.movie {
            if let Some(url) = self.spoofed_url.clone() {
                movie.set_url(url);
            }
            player_lock.mutate_with_update_context(|context| {
                context.set_root_movie(movie);
            });
        }
        drop(player_lock);
        player
    }
}

impl Default for PlayerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct DragObject<'gc> {
    /// The display object being dragged.
    pub display_object: DisplayObject<'gc>,

    /// The last seen mouse position.
    #[collect(require_static)]
    pub last_mouse_position: Point<Twips>,

    /// Whether the dragged object is locked to the center of the mouse position, or locked to the
    /// point where the user first clicked it.
    #[collect(require_static)]
    pub lock_center: bool,

    /// The bounding rectangle where the clip will be maintained.
    #[collect(require_static)]
    pub constraint: Rectangle<Twips>,
}

fn should_suppress_drag_avm2(avm2_stage: bool, avm2_target: bool) -> bool {
    avm2_stage && avm2_target
}

fn should_suppress_release_outside_rollover_avm2(
    avm2_target: bool,
    avm2_stage: bool,
    rollover_already_queued: bool,
) -> bool {
    avm2_target && (avm2_stage || rollover_already_queued)
}

#[cfg(test)]
mod mouse_state_tests {
    use super::{should_suppress_drag_avm2, should_suppress_release_outside_rollover_avm2};

    #[test]
    fn avm2_drag_out_and_back_suppress_only_the_paired_dispatch() {
        // A -> B and B -> A both pair the pressed object's drag event with a roll event.
        assert!(should_suppress_drag_avm2(true, true));
        assert!(!should_suppress_drag_avm2(false, true));
        assert!(!should_suppress_drag_avm2(true, false));
        assert!(!should_suppress_drag_avm2(false, false));
    }

    #[test]
    fn release_over_avm2_target_suppresses_previously_emitted_rollover() {
        // B was already hovered before release, or MouseUp itself moved from A to B.
        assert!(should_suppress_release_outside_rollover_avm2(true, true, false));
        assert!(should_suppress_release_outside_rollover_avm2(true, true, true));
        // Mixed content: retain the event unless this MouseUp already queued a rollover.
        assert!(!should_suppress_release_outside_rollover_avm2(true, false, false));
        assert!(should_suppress_release_outside_rollover_avm2(true, false, true));
        // AVM1 targets keep their original event path regardless of stage mode.
        assert!(!should_suppress_release_outside_rollover_avm2(false, true, true));
        assert!(!should_suppress_release_outside_rollover_avm2(false, false, false));
    }
}

fn run_mouse_pick<'gc>(
    context: &mut UpdateContext<'gc>,
    require_button_mode: bool,
) -> Option<InteractiveObject<'gc>> {
    context.stage.iter_render_list().rev().find_map(|level| {
        level.as_interactive().and_then(|l| {
            if l.as_displayobject().movie().is_action_script_3() {
                let pick = l
                    .mouse_pick_avm2(context, *context.mouse_position, require_button_mode)
                    .combine_with_parent(context.stage.into());

                if let Avm2MousePick::Hit(target) = pick {
                    if target == context.stage.into() {
                        // The caller does not expect the stage to be the target, instead return
                        // None. We can end up here because the root objects of stages and
                        // loaders do not accept hit events. (handled by combine_with_parent)
                        return None;
                    }
                    Some(target)
                } else {
                    None
                }
            } else {
                l.mouse_pick_avm1(context, *context.mouse_position, require_button_mode)
            }
        })
    })
}

#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
pub enum PlayerRuntime {
    #[default]
    FlashPlayer,
    AIR,
}

impl fmt::Display for PlayerRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PlayerRuntime::AIR => "air",
            PlayerRuntime::FlashPlayer => "flash_player",
        })
    }
}

pub struct ParseEnumError;

impl FromStr for PlayerRuntime {
    type Err = ParseEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let player_runtime = match s {
            "air" => PlayerRuntime::AIR,
            "flash_player" => PlayerRuntime::FlashPlayer,
            _ => return Err(ParseEnumError),
        };
        Ok(player_runtime)
    }
}

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
pub enum PlayerMode {
    /// Represents the release version of Flash Player, i.e. flashplayer.
    #[default]
    Release,

    /// Represents the debug version of Flash Player, i.e. flashplayerdebugger.
    Debug,
}
