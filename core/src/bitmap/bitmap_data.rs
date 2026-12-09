use crate::avm2::object::BitmapDataObject;
use crate::context::RenderContext;
use crate::display_object::{BoundsMode, DisplayObject, DisplayObjectWeak, TDisplayObject};
use bitflags::bitflags;
use gc_arena::lock::GcRefLock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::{
    Bitmap, BitmapFormat, BitmapHandle, PixelRegion, PixelSnapping, SyncHandle,
};
use ruffle_wstr::WStr;
use std::cell::{Cell, Ref};
use std::fmt::Debug;
use std::ops::{Deref, DerefMut, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use swf::{Rectangle, Twips};
use tracing::instrument;

static LIVE_CPU_BITMAP_BYTES: AtomicU64 = AtomicU64::new(0);

/// Capacity in bytes of live CPU-side bitmap pixel buffers.
pub fn live_cpu_bitmap_bytes() -> u64 {
    LIVE_CPU_BITMAP_BYTES.load(Ordering::Relaxed)
}

#[derive(Debug)]
struct TrackedPixels {
    pixels: Vec<Color>,
    counter: &'static AtomicU64,
}

impl TrackedPixels {
    fn new(pixels: Vec<Color>) -> Self {
        Self::with_counter(pixels, &LIVE_CPU_BITMAP_BYTES)
    }

    fn with_counter(pixels: Vec<Color>, counter: &'static AtomicU64) -> Self {
        counter.fetch_add((pixels.capacity() * std::mem::size_of::<Color>()) as u64, Ordering::Relaxed);
        Self { pixels, counter }
    }

    /// Drops the backing buffer and removes exactly its capacity from the counter.
    fn clear_and_shrink(&mut self) {
        let bytes = (self.pixels.capacity() * std::mem::size_of::<Color>()) as u64;
        self.pixels = Vec::new();
        self.counter.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// Frames since startup, used to age CPU-side bitmap pixel buffers.
static CPU_BITMAP_FRAME: AtomicU64 = AtomicU64::new(0);

/// Number of `BitmapData` CPU buffers released by cold eviction so far.
static EVICTED_CPU_BITMAPS: AtomicU64 = AtomicU64::new(0);

/// Bytes released by cold CPU-buffer eviction so far.
static EVICTED_CPU_BITMAP_BYTES: AtomicU64 = AtomicU64::new(0);

/// Advances the cold-CPU clock. Called once per player tick.
pub fn note_cpu_bitmap_frame() -> u64 {
    CPU_BITMAP_FRAME.fetch_add(1, Ordering::Relaxed) + 1
}

/// Current value of the cold-CPU clock.
pub fn cpu_bitmap_frame() -> u64 {
    CPU_BITMAP_FRAME.load(Ordering::Relaxed)
}

/// How many `BitmapData` CPU buffers have been released by cold eviction.
pub fn evicted_cpu_bitmaps() -> u64 {
    EVICTED_CPU_BITMAPS.load(Ordering::Relaxed)
}

/// How many bytes of `BitmapData` CPU buffers have been released by cold eviction.
pub fn evicted_cpu_bitmap_bytes() -> u64 {
    EVICTED_CPU_BITMAP_BYTES.load(Ordering::Relaxed)
}

/// CPU buffers smaller than this are not worth evicting.
const MIN_EVICT_CPU_BITMAP_BYTES: u64 = 16 * 1024;

/// Frames of CPU inactivity before a GPU-authoritative bitmap may release its
/// CPU pixel copy. Defaults to 600 frames (~20 s at 30 FPS).
///
/// `MOLEHERO_EVICT_CPU_BITMAPS=0` disables the feature for A/B runs; any other
/// integer overrides the threshold.
fn cold_cpu_evict_frames() -> Option<u64> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<Option<u64>> = OnceLock::new();
    *CACHE.get_or_init(|| match std::env::var("MOLEHERO_EVICT_CPU_BITMAPS") {
        Ok(value) => {
            let value = value.trim();
            if value == "0" {
                None
            } else {
                Some(value.parse::<u64>().ok().filter(|frames| *frames > 0).unwrap_or(600))
            }
        }
        Err(_) => Some(600),
    })
}

impl Clone for TrackedPixels {
    fn clone(&self) -> Self {
        Self::with_counter(self.pixels.clone(), self.counter)
    }
}

impl Drop for TrackedPixels {
    fn drop(&mut self) {
        self.counter.fetch_sub((self.pixels.capacity() * std::mem::size_of::<Color>()) as u64, Ordering::Relaxed);
    }
}

impl Deref for TrackedPixels {
    type Target = Vec<Color>;
    fn deref(&self) -> &Self::Target { &self.pixels }
}
impl DerefMut for TrackedPixels {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.pixels }
}

/// Tracks changes to vector capacity made through the raw pixel API.
pub struct BitmapPixelsMut<'a> {
    pixels: &'a mut TrackedPixels,
    old_capacity: usize,
}
impl Deref for BitmapPixelsMut<'_> {
    type Target = Vec<Color>;
    fn deref(&self) -> &Self::Target { &self.pixels.pixels }
}
impl DerefMut for BitmapPixelsMut<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.pixels.pixels }
}
impl Drop for BitmapPixelsMut<'_> {
    fn drop(&mut self) {
        let current = self.pixels.pixels.capacity();
        let size = std::mem::size_of::<Color>() as u64;
        if current > self.old_capacity {
            self.pixels.counter.fetch_add((current - self.old_capacity) as u64 * size, Ordering::Relaxed);
        } else if current < self.old_capacity {
            self.pixels.counter.fetch_sub((self.old_capacity - current) as u64 * size, Ordering::Relaxed);
        }
    }
}

/// An implementation of the Lehmer/Park-Miller random number generator
/// Uses the fixed parameters m = 2,147,483,647 and a = 16,807
pub struct LehmerRng {
    x: u32,
}

impl LehmerRng {
    pub fn with_seed(seed: u32) -> Self {
        Self { x: seed }
    }

    /// Generate the next value in the sequence via the following formula
    /// X_(k+1) = a * X_k mod m
    pub fn random(&mut self) -> u32 {
        self.x = ((self.x as u64).overflowing_mul(16_807).0 % 2_147_483_647) as u32;
        self.x
    }

    pub fn random_range(&mut self, rng: Range<u8>) -> u8 {
        rng.start + (self.random() % ((rng.end - rng.start) as u32 + 1)) as u8
    }
}

/// This can represent both a premultiplied and an unmultiplied ARGB color value.
///
/// Note that most operations only make sense on one of these representations:
/// For example, blending on premultiplied values, and applying a `ColorTransform` on
/// unmultiplied values. Make sure to convert the color to the correct form beforehand.
// TODO: Maybe split the type into `PremultipliedColor(u32)` and
//   `UnmultipliedColor(u32)`?
#[derive(
    Debug, Default, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, bytemuck::Pod, bytemuck::Zeroable,
)]
#[repr(C, align(4))]
pub struct Color {
    // Note: even though AS2/AS3 represent colors as (little-endian) BGRA `u32`s, this is stored
    // in RGBA order to be compatible with what the render backend expects.
    // TODO: consider switching renderers to use BGRA to avoid byteswaps when talking to ActionScript?
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

#[derive(Debug, Clone)]
pub enum BitmapDataDrawError {
    Unimplemented,
}

impl Color {
    #[must_use]
    pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[must_use]
    pub fn bgra_u32(bgra: u32) -> Self {
        let [b, g, r, a] = bgra.to_le_bytes();
        Self { r, g, b, a }
    }

    pub fn to_bgra_u32(&self) -> u32 {
        u32::from_le_bytes([self.b, self.g, self.r, self.a])
    }

    pub fn blue(&self) -> u8 {
        self.b
    }

    pub fn green(&self) -> u8 {
        self.g
    }

    pub fn red(&self) -> u8 {
        self.r
    }

    pub fn alpha(&self) -> u8 {
        self.a
    }

    #[must_use]
    pub fn to_premultiplied_alpha(self, transparency: bool) -> Self {
        // This has some accuracy issues with some alpha values

        let old_alpha = if transparency { self.alpha() } else { 255 };

        let a = old_alpha as u32;
        let r = ((self.red() as u32 * a + 127) / 255) as u8;
        let g = ((self.green() as u32 * a + 127) / 255) as u8;
        let b = ((self.blue() as u32 * a + 127) / 255) as u8;

        Self::rgba(r, g, b, old_alpha)
    }

    #[must_use]
    pub fn to_un_multiplied_alpha(self) -> Self {
        // We need to match Flash's results, and this lookup table was generated by brute force.
        // For each alpha value, every value between 0..256^3 was tested to see if it produced the
        // correct color value when reversing the premultiplication.
        // Source code used to generate this table can be found at:
        // https://gist.github.com/pdewacht/614b428cd42c2052dc0fd292516c9f9f
        const FLASH_PREMUL_FACTOR: [u32; 256] = [
            0, 16678912, 8339456, 5559638, 4169728, 3335783, 2779819, 2386603, 2086230, 1855488,
            1667892, 1518251, 1391151, 1285234, 1193302, 1111928, 1043895, 981113, 927744, 879275,
            834621, 795535, 759126, 726358, 695839, 668183, 642538, 618737, 596651, 576171, 555964,
            538706, 522104, 506319, 490557, 477321, 464038, 451353, 439544, 428244, 417582, 407500,
            397768, 388535, 379630, 371117, 363179, 355235, 348050, 340965, 334052, 327038, 321269,
            315077, 309159, 303586, 298189, 293092, 287981, 283080, 278251, 273892, 269268, 265179,
            261087, 256971, 253160, 249322, 245508, 242164, 238575, 235245, 231859, 228848, 225785,
            222712, 219616, 216827, 213985, 211432, 208835, 206075, 203750, 201196, 198895, 196223,
            194301, 191987, 189686, 187636, 185559, 183426, 181453, 179444, 177638, 175855, 174054,
            171948, 170489, 168695, 166889, 165365, 163519, 162045, 160508, 158970, 157429, 156150,
            154610, 153081, 151803, 150511, 148986, 147709, 146420, 145116, 143868, 142586, 141545,
            140277, 139194, 137957, 136954, 135676, 134652, 133621, 132604, 131577, 130552, 129527,
            128508, 127476, 126451, 125432, 124670, 123645, 122818, 121847, 121082, 120060, 119288,
            118263, 117502, 116720, 115967, 115195, 114424, 113655, 112893, 112125, 111356, 110563,
            109811, 109048, 108287, 107766, 107004, 106236, 105724, 104953, 104434, 103676, 102904,
            102375, 101879, 101119, 100604, 99834, 99321, 98813, 98112, 97533, 97019, 96509, 95994,
            95486, 94713, 94185, 93689, 93179, 92667, 92149, 91643, 91129, 90621, 90068, 89597,
            89342, 88829, 88318, 87804, 87294, 87034, 86523, 85994, 85499, 85245, 84732, 84222,
            83956, 83450, 82937, 82685, 82173, 81840, 81405, 80889, 80638, 80127, 79862, 79354,
            79103, 78590, 78332, 78077, 77565, 77308, 76795, 76541, 76284, 75766, 75518, 75262,
            74748, 74493, 74238, 73691, 73470, 73214, 72959, 72447, 72189, 71935, 71671, 71166,
            70911, 70651, 70399, 70140, 69886, 69615, 69116, 68861, 68603, 68350, 68093, 67839,
            67576, 67326, 67070, 66813, 66556, 66302, 66046, 65791, 65408,
        ];

        let alpha_factor = FLASH_PREMUL_FACTOR[self.alpha() as usize];
        let unmultiply = |c| ((c as u32 * alpha_factor + 0x8000) >> 16) as u8;

        let r = unmultiply(self.red());
        let g = unmultiply(self.green());
        let b = unmultiply(self.blue());

        Self::rgba(r, g, b, self.alpha())
    }

    #[must_use]
    pub fn with_alpha(&self, alpha: u8) -> Self {
        Self::rgba(self.red(), self.green(), self.blue(), alpha)
    }

    /// # Arguments
    ///
    /// * `self` - Must be in premultiplied form.
    /// * `source` - Must be in premultiplied form.
    #[must_use]
    pub fn blend_over(&self, source: &Self) -> Self {
        // The following formula was verified against Flash Player output across
        // the full 0..255 alpha range.
        let inv_sa = 256 - source.alpha() as u16;
        let r = source.red() + ((self.red() as u16 * inv_sa) >> 8) as u8;
        let g = source.green() + ((self.green() as u16 * inv_sa) >> 8) as u8;
        let b = source.blue() + ((self.blue() as u16 * inv_sa) >> 8) as u8;
        let a = source.alpha() + ((self.alpha() as u16 * inv_sa) >> 8) as u8;
        Self::rgba(r, g, b, a)
    }

    fn slice_as_rgba(slice: &[Self]) -> &[u8] {
        bytemuck::cast_slice(slice)
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("{:#x}", self.to_bgra_u32()))
    }
}

impl From<Color> for u32 {
    fn from(c: Color) -> Self {
        c.to_bgra_u32()
    }
}

impl From<u32> for Color {
    fn from(i: u32) -> Self {
        Color::bgra_u32(i)
    }
}

impl From<swf::Color> for Color {
    fn from(c: swf::Color) -> Self {
        Self::rgba(c.r, c.g, c.b, c.a)
    }
}

impl From<Color> for swf::Color {
    fn from(c: Color) -> Self {
        let r = c.red();
        let g = c.green();
        let b = c.blue();
        let a = c.alpha();
        Self { r, g, b, a }
    }
}

bitflags! {
    pub struct ChannelOptions: u8 {
        const RED = 1 << 0;
        const GREEN = 1 << 1;
        const BLUE = 1 << 2;
        const ALPHA = 1 << 3;
        const RGB = Self::RED.bits() | Self::GREEN.bits() | Self::BLUE.bits();
    }
}

#[derive(Copy, Clone, Collect, Debug)]
#[collect(no_drop)]
pub struct BitmapData<'gc>(BitmapRawDataWrapper<'gc>);

impl<'gc> BitmapData<'gc> {
    pub fn new(
        mc: &Mutation<'gc>,
        width: u32,
        height: u32,
        transparency: bool,
        fill_color: u32,
    ) -> Self {
        let data = BitmapRawData::new(width, height, transparency, fill_color);
        let bytes = data.pixels.capacity() * std::mem::size_of::<Color>();
        let data = BitmapRawDataWrapper::new(Gc::new(mc, data.into()));
        crate::context::charge_external_allocation(mc.metrics(), bytes);

        Self(data)
    }

    pub fn new_with_pixels(
        mc: &Mutation<'gc>,
        width: u32,
        height: u32,
        transparency: bool,
        pixels: Vec<Color>,
    ) -> Self {
        let data = BitmapRawData::new_with_pixels(width, height, transparency, pixels);
        let bytes = data.pixels.capacity() * std::mem::size_of::<Color>();
        let data = BitmapRawDataWrapper::new(Gc::new(mc, data.into()));
        crate::context::charge_external_allocation(mc.metrics(), bytes);

        Self(data)
    }

    pub fn dummy(mc: &Mutation<'gc>) -> Self {
        Self(BitmapRawDataWrapper::dummy(mc))
    }

    pub fn clone_data(
        &self,
        mc: &Mutation<'gc>,
        renderer: &mut dyn RenderBackend,
    ) -> BitmapData<'gc> {
        let data = self.0.clone_data(renderer);
        let bytes = data.pixels.capacity() * std::mem::size_of::<Color>();
        let data = BitmapRawDataWrapper::new(Gc::new(mc, data.into()));
        crate::context::charge_external_allocation(mc.metrics(), bytes);
        Self(data)
    }

    pub fn sync(&self, renderer: &mut dyn RenderBackend) -> GcRefLock<'gc, BitmapRawData<'gc>> {
        self.0.sync(renderer)
    }

    pub fn bitmap_handle(
        &self,
        gc_context: &Mutation<'gc>,
        renderer: &mut dyn RenderBackend,
    ) -> BitmapHandle {
        self.0.bitmap_handle(gc_context, renderer)
    }

    pub fn overwrite_cpu_pixels_from_gpu(
        &self,
        mc: &Mutation<'gc>,
    ) -> (GcRefLock<'gc, BitmapRawData<'gc>>, Option<PixelRegion>) {
        self.0.overwrite_cpu_pixels_from_gpu(mc)
    }

    pub fn read_area(
        &self,
        read_area: PixelRegion,
        renderer: &mut dyn RenderBackend,
    ) -> Ref<'_, BitmapRawData<'gc>> {
        self.0.read_area(read_area, renderer)
    }

    /// Reads a single pixel, borrowing the pixel buffer only once.
    ///
    /// Also returns the bitmap's transparency flag so callers can un-premultiply
    /// without a second borrow.
    pub fn read_pixel32(
        &self,
        x: u32,
        y: u32,
        renderer: &mut dyn RenderBackend,
    ) -> Option<(Color, bool)> {
        self.0.read_pixel32(x, y, renderer)
    }

    pub fn height(&self) -> u32 {
        self.0.height()
    }

    pub fn width(&self) -> u32 {
        self.0.width()
    }

    pub fn object2(&self) -> Option<BitmapDataObject<'gc>> {
        self.0.object2()
    }

    pub fn disposed(&self) -> bool {
        self.0.disposed()
    }

    pub fn transparency(&self) -> bool {
        self.0.transparency()
    }

    pub fn check_valid(
        &self,
        activation: &mut crate::avm2::Activation<'_, 'gc>,
    ) -> Result<(), crate::avm2::Error<'gc>> {
        self.0.check_valid(activation)
    }

    pub fn dispose(&self, mc: &Mutation<'gc>) {
        self.0.dispose(mc);
    }

    pub fn init_object2(&self, mc: &Mutation<'gc>, object: BitmapDataObject<'gc>) {
        self.0.init_object2(mc, object);
    }

    pub fn remove_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
        self.0.remove_display_object(mc, callback);
    }

    pub fn add_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
        self.0.add_display_object(mc, callback);
    }

    pub fn render(
        &self,
        smoothing: bool,
        context: &mut RenderContext<'_, 'gc>,
        pixel_snapping: PixelSnapping,
    ) {
        self.0.render(smoothing, context, pixel_snapping);
    }

    pub fn can_read(&self, read_area: PixelRegion) -> bool {
        self.0.can_read(read_area)
    }

    #[cfg(feature = "egui")]
    pub fn debug_sync_status(&self) -> std::borrow::Cow<'static, str> {
        self.0.debug_sync_status()
    }

    pub fn is_point_in_bounds(&self, x: i32, y: i32) -> bool {
        self.0.is_point_in_bounds(x, y)
    }

    pub fn ptr_eq(&self, other: BitmapData<'gc>) -> bool {
        self.0.ptr_eq(other.0)
    }
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct BitmapRawData<'gc> {
    /// The pixels in the bitmap, stored as a array of pre-multiplied ARGB colour values
    #[collect(require_static)]
    pixels: TrackedPixels,

    width: u32,
    height: u32,
    transparency: bool,

    // Note that it's technically possible to have a BitmapData with zero width and height,
    // (by embedding it in the SWF instead of using the BitmapData constructor),
    // so we need a separate 'disposed' flag.
    disposed: bool,

    /// The bitmap handle for this data.
    ///
    /// This is lazily initialized; a value of `None` indicates that
    /// initialization has not yet happened.
    #[collect(require_static)]
    bitmap_handle: Option<BitmapHandle>,

    /// The AVM2 side of this `BitmapData`.
    ///
    /// AVM1 cannot retrieve `BitmapData` back from the display object tree, so
    /// this does not need to hold an AVM1 object.
    avm2_object: Option<BitmapDataObject<'gc>>,

    /// A list of display objects that are backed by this BitmapData
    display_objects: Vec<DisplayObjectWeak<'gc>>,

    #[collect(require_static)]
    dirty_state: DirtyState,

    /// Frame number of the last CPU-side pixel access.
    #[collect(require_static)]
    last_cpu_access_frame: Cell<u64>,

    /// Set when the CPU pixel buffer was released and must be rebuilt from the
    /// GPU texture before the next CPU-side access.
    cpu_pixels_evicted: bool,

    /// Holds an egui texture handle, used for rendering this Bitmap in the debug ui.
    /// This is automatically set to `None` when the texture is updated (either from
    /// marking the CPU side dirty, or from performing a GPU -> CPU sync).
    #[cfg(feature = "egui")]
    pub egui_texture: std::cell::RefCell<Option<egui::TextureHandle>>,
}

#[derive(Clone, Debug)]
pub enum DirtyState {
    // Both the CPU and GPU pixels are up to date. We do not need to wait for any syncs to complete
    Clean,

    // The CPU pixels have been modified, and need to be synced to the GPU via `update_dirty_texture`
    CpuModified(PixelRegion),

    // The GPU pixels have been modified, and need to be synced to the CPU via `BitmapRawDataWrapper::sync`
    GpuModified(Box<dyn SyncHandle>, PixelRegion),

    // The consumed readback failed. Preserve the GPU dirty region and any
    // later CPU writes until a full readback can be merged successfully.
    ReadbackFailed(PixelRegion, Option<PixelRegion>),
}

mod wrapper {
    use crate::avm2::object::BitmapDataObject;
    use crate::context::RenderContext;
    use crate::display_object::DisplayObjectWeak;
    use gc_arena::barrier::Write;
    use gc_arena::lock::GcRefLock;
    use gc_arena::{Collect, Gc, Mutation};
    use ruffle_render::backend::RenderBackend;
    use ruffle_render::bitmap::{BitmapHandle, PixelRegion, PixelSnapping};
    use ruffle_render::commands::CommandHandler;
    use std::cell::{Cell, Ref};

    use super::{
        BitmapRawData, Color, DirtyState, TrackedPixels, copy_pixels_to_bitmapdata,
        cold_cpu_evict_frames, cpu_bitmap_frame,
    };

    /// A wrapper type that ensures that we always wait for a pending
    /// GPU -> CPU sync to complete (using `sync_handle`) before accessing
    /// the CPU-side pixels.
    ///
    /// This is overly conservative - we perform a sync before allowing any access
    /// to the underlying `BitmapData`, even if we wouldn't be accessing the pixels.
    /// Implementing more fine-grained tracking turned out to be extremely invasive,
    /// and made the code much less readable. This should be enough for the simple
    /// case where ActionScript calls `BitmapData.draw`, and then doesn't interact
    /// with the Bitmap/BitmapData object at all for some time.
    ///
    /// There are three ways that this type gets used:
    /// 1. Blocking on the current GPU->CPU sync via the `sync` method,
    ///    and obtainng a `GcRefLock<'gc, BitmapData<'gc>>` (or implicily through `as_bitmap_data`).
    ///    This is done for the vast majority of BitmapData AS2/AS3 methods, as they need to access CPU-side pixels.
    /// 2. Ignoring the current GPU->CPU sync state. This is done by the `render` method defined on this type,
    ///    since rendering only uses GPU-side data, and ignores CPU-side pixels entirely.
    /// 3. Explicitly cancelling any in-progress GPU->CPU sync via `overwrite_cpu_pixels_from_gpu`. This is
    ///    used by `BitmapData.draw` and `BitmapData.apply_filter`, since the new rendering result will completely
    ///    replace the current CPU-side pixels. This performs a CPU -> GPU sync, to ensure that the GPU side
    ///    is up to date before we overwrite the CPU-side pixels.
    ///    In the future, we could explore using this in additional
    ///    cases where we know that the entire CPU-side pixel array will be overwritten without being read
    ///    (e.g. `BitmapData.fillRect` with a rectangle covering the entire bitmap). However, `overwrite_cpu_pixels`
    ///    is always a performance optimization, and can always be safely replaced with `sync` (at the cost of worse performance)
    ///
    /// Note that we also perform CPU-GPU syncs from `BitmapData.update_dirty_texture` when `dirty` is set.
    /// `sync_handle` and `dirty` can never be set at the same time - we can only have one of them set, or none of them set.
    #[derive(Copy, Clone, Collect, Debug)]
    #[collect(no_drop)]
    pub struct BitmapRawDataWrapper<'gc>(GcRefLock<'gc, BitmapRawData<'gc>>);

    impl<'gc> BitmapRawDataWrapper<'gc> {
        pub fn new(data: GcRefLock<'gc, BitmapRawData<'gc>>) -> Self {
            BitmapRawDataWrapper(data)
        }

        // Creates a dummy BitmapData with no pixels or handle, marked as disposed.
        // This is used for AS3 `Bitmap` instances without a corresponding AS3 `BitmapData` instance.
        // Marking it as disposed skips rendering, and the unset `avm2_object` will cause this to
        // be inaccessible to AS3 code.
        pub fn dummy(mc: &Mutation<'gc>) -> Self {
            BitmapRawDataWrapper(Gc::new(
                mc,
                BitmapRawData {
                    pixels: TrackedPixels::new(Vec::new()),
                    width: 0,
                    height: 0,
                    transparency: false,
                    disposed: true,
                    bitmap_handle: None,
                    avm2_object: None,
                    display_objects: vec![],
                    dirty_state: DirtyState::Clean,
                    last_cpu_access_frame: Cell::new(0),
                    cpu_pixels_evicted: false,
                    #[cfg(feature = "egui")]
                    egui_texture: Default::default(),
                }
                .into(),
            ))
        }

        /// Clones the underlying data, producing a new `BitmapData`
        /// that has no GPU texture or associated display objects
        pub fn clone_data(&self, renderer: &mut dyn RenderBackend) -> BitmapRawData<'gc> {
            // Sync from the GPU to CPU, since our new BitmapData starts out
            // with no GPU texture
            let data = self.sync(renderer).borrow();
            BitmapRawData {
                pixels: data.pixels.clone(),
                width: data.width,
                height: data.height,
                transparency: data.transparency,
                disposed: data.disposed,
                bitmap_handle: None,
                avm2_object: None,
                display_objects: vec![],
                // We have no GPU texture, so there's no need to mark as dirty
                dirty_state: DirtyState::Clean,
                last_cpu_access_frame: Cell::new(0),
                cpu_pixels_evicted: false,
                #[cfg(feature = "egui")]
                egui_texture: Default::default(),
            }
        }

        // Provides access to the underlying `BitmapData`. If a GPU -> CPU sync
        // is in progress, waits for it to complete
        pub fn sync(&self, renderer: &mut dyn RenderBackend) -> GcRefLock<'gc, BitmapRawData<'gc>> {
            // SAFETY: The only fields that can store gc pointers are `avm2_object` and `dirty_callbacks`,
            // which we don't update here. Ideally, we would refactor this so that
            // `BitmapData` doesn't contain any gc pointers, allowing us to use a normal
            // `RefCell` instead of a `RefLock`.
            let mut write = unsafe { Write::assume(Gc::as_ref(self.0)) }
                .unlock()
                .borrow_mut();
            write.restore_cpu_pixels(renderer);
            write.touch_cpu_pixels();
            match std::mem::replace(&mut write.dirty_state, DirtyState::Clean) {
                DirtyState::GpuModified(sync_handle, bounds) => {
                    let result = renderer.resolve_sync_handle(
                        sync_handle,
                        Box::new(|buffer, buffer_width| {
                            copy_pixels_to_bitmapdata(&mut write, buffer, buffer_width, bounds)
                        }),
                    );
                    match result {
                        Ok(()) => {
                            write.dirty_state = DirtyState::Clean;
                            #[cfg(feature = "egui")]
                            write.egui_texture.borrow_mut().take();
                        }
                        Err(error) => {
                            tracing::warn!("Failed to sync BitmapData: {error}");
                            write.dirty_state = DirtyState::ReadbackFailed(bounds, None);
                        }
                    }
                }
                DirtyState::ReadbackFailed(bounds, cpu_modified) => {
                    let mut captured = None;
                    let result = if let Some(handle) = write.bitmap_handle.clone() {
                        renderer.readback_bitmap(&handle, &mut |buffer, pitch| {
                            captured = Some((buffer.to_vec(), pitch));
                        })
                    } else {
                        Err(ruffle_render::error::Error::ReadbackFailed("bitmap handle missing".into()))
                    };
                    let full = write.full_region();
                    let data = captured.filter(|(bytes, pitch)| {
                        (*pitch as u64) >= u64::from(full.width()) * 4
                            && u64::from(*pitch) * u64::from(full.height()) <= bytes.len() as u64
                    });
                    if result.is_ok() && let Some((buffer, pitch)) = data {
                        let saved = cpu_modified.map(|_| write.pixels().to_vec());
                        copy_pixels_to_bitmapdata(&mut write, &buffer, pitch, full);
                        if let (Some(area), Some(saved)) = (cpu_modified, saved) {
                            let width = write.width() as usize;
                            for y in area.y_min..area.y_max {
                                let start = y as usize * width + area.x_min as usize;
                                let end = y as usize * width + area.x_max as usize;
                                write.raw_pixels_mut()[start..end].copy_from_slice(&saved[start..end]);
                            }
                            write.dirty_state = DirtyState::CpuModified(area);
                        } else {
                            write.dirty_state = DirtyState::Clean;
                        }
                    } else {
                        if let Err(error) = result { tracing::warn!("BitmapData readback retry failed: {error}"); }
                        write.dirty_state = DirtyState::ReadbackFailed(bounds, cpu_modified);
                    }
                }
                old_state => write.dirty_state = old_state,
            }
            self.0
        }

        /// Provides access to the underlying `BitmapHandle`.
        /// If the CPU pixels are dirty, syncs them to the GPU.
        /// If the GPU pixels are dirty, then handle is returned immediately
        /// without waiting for the sync to complete, as a BitmapHandle can
        /// only be used to access the GPU data. Unlike `overwrite_cpu_pixels_from_gpu`,
        /// this does not cancel the GPU -> CPU sync.
        pub fn bitmap_handle(
            &self,
            gc_context: &Mutation<'gc>,
            renderer: &mut dyn RenderBackend,
        ) -> BitmapHandle {
            let mut bitmap_data = self.0.borrow_mut(gc_context);
            bitmap_data.update_dirty_texture(renderer);
            bitmap_data.bitmap_handle(renderer)
        }

        /// Provides access to the underlying `BitmapData`.
        /// This should only be used when you will be overwriting the entire
        /// `pixels` vec without reading from it. Cancels any in-progress GPU -> CPU sync.
        /// This does not sync from cpu to gpu.
        pub fn overwrite_cpu_pixels_from_gpu(
            &self,
            mc: &Mutation<'gc>,
        ) -> (GcRefLock<'gc, BitmapRawData<'gc>>, Option<PixelRegion>) {
            let mut write = self.0.borrow_mut(mc);
            if write.cpu_pixels_evicted {
                // We only reach this path when the caller is about to overwrite
                // part of the CPU pixels; keep the GPU data authoritative and let
                // the next sync refill the whole buffer.
                write.ensure_cpu_pixels_buffer();
                write.dirty_state =
                    DirtyState::ReadbackFailed(PixelRegion::for_whole_size(write.width, write.height), None);
            }
            // Acting as a draw target is a CPU access at the current frame;
            // once cold and Clean (GPU authoritative) it may be evicted.
            write.last_cpu_access_frame.set(cpu_bitmap_frame());
            let dirty_rect = match write.dirty_state {
                DirtyState::GpuModified(_, rect) => {
                    write.dirty_state = DirtyState::Clean;
                    Some(rect)
                }
                DirtyState::ReadbackFailed(rect, _) => {
                    write.dirty_state = DirtyState::Clean;
                    Some(rect)
                }
                DirtyState::CpuModified(_) | DirtyState::Clean => None,
            };
            #[cfg(feature = "egui")]
            write.egui_texture.borrow_mut().take();
            (self.0, dirty_rect)
        }

        /// Provides read access to the BitmapData pixels.
        /// Only the provided region is guaranteed to be up-to-date.
        /// It is an error to access any other pixels outside of that region.
        pub fn read_area(
            &self,
            read_area: PixelRegion,
            renderer: &mut dyn RenderBackend,
        ) -> Ref<'_, BitmapRawData<'gc>> {
            let needs_update = {
                let read = self.0.borrow();
                read.cpu_pixels_evicted
                    || match read.dirty_state {
                        DirtyState::GpuModified(_, area) | DirtyState::ReadbackFailed(area, _) => {
                            area.intersects(read_area)
                        }
                        _ => false,
                    }
            };
            if needs_update {
                self.sync(renderer);
            }
            let read = self.0.borrow();
            read.last_cpu_access_frame.set(cpu_bitmap_frame());
            read
        }

        /// Reads a single pixel, returning the raw (premultiplied) color and
        /// whether this bitmap stores transparency.
        ///
        /// `BitmapData.getPixel`/`getPixel32` are called hundreds of thousands of
        /// times per second by code that scans bitmaps, and they used to borrow
        /// this lock up to five times per pixel (width, height, disposed,
        /// dirty_state, then the pixel itself). This does it with a single borrow
        /// in the common case, and only drops it to wait for a pending GPU
        /// readback when the pixel lies inside the dirty region.
        ///
        /// Returns `None` when the coordinates are out of bounds, which includes a
        /// disposed bitmap since disposing resets its size to zero.
        pub fn read_pixel32(
            &self,
            x: u32,
            y: u32,
            renderer: &mut dyn RenderBackend,
        ) -> Option<(Color, bool)> {
            {
                let read = self.0.borrow();
                if read.disposed || x >= read.width || y >= read.height {
                    return None;
                }
                let needs_update = read.cpu_pixels_evicted
                    || match read.dirty_state {
                        DirtyState::GpuModified(_, area) | DirtyState::ReadbackFailed(area, _) => {
                            area.intersects(PixelRegion::for_pixel(x, y))
                        }
                        _ => false,
                    };
                if !needs_update {
                    return Some((read.get_pixel32_raw(x, y), read.transparency));
                }
            }

            // The pixel is inside a region the GPU still owns: wait for the readback
            // and read it again. `sync` replaces `dirty_state`, so this happens at
            // most once per dirty region.
            self.sync(renderer);

            let read = self.0.borrow();
            if read.disposed || x >= read.width || y >= read.height {
                return None;
            }
            Some((read.get_pixel32_raw(x, y), read.transparency))
        }

        // These methods do not require a sync to complete, as they do not depend on the
        // CPU-side pixels. They are implemented directly on `BitmapRawDataWrapper`, allowing
        // callers to avoid calling sync()

        pub fn height(&self) -> u32 {
            self.0.borrow().height
        }

        pub fn width(&self) -> u32 {
            self.0.borrow().width
        }

        pub fn object2(&self) -> Option<BitmapDataObject<'gc>> {
            self.0.borrow().object2()
        }

        pub fn disposed(&self) -> bool {
            self.0.borrow().disposed
        }

        pub fn transparency(&self) -> bool {
            self.0.borrow().transparency
        }

        pub fn check_valid(
            &self,
            activation: &mut crate::avm2::Activation<'_, 'gc>,
        ) -> Result<(), crate::avm2::Error<'gc>> {
            if self.disposed() {
                Err(crate::avm2::error::make_error_2015(activation))
            } else {
                Ok(())
            }
        }

        pub fn dispose(&self, mc: &Mutation<'gc>) {
            self.0.borrow_mut(mc).dispose();
        }

        pub fn init_object2(&self, mc: &Mutation<'gc>, object: BitmapDataObject<'gc>) {
            self.0.borrow_mut(mc).avm2_object = Some(object);
        }

        pub fn remove_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
            // [NA] Removing is a rare operation, whereas insert is often, and iteration is extremely frequent.
            // The list will typically be 0-1 entries long too, so I think retain is fine for quick iteration.
            self.0
                .borrow_mut(mc)
                .display_objects
                .retain(|c| !std::ptr::eq(c.as_ptr(), callback.as_ptr()))
        }

        pub fn add_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
            self.0.borrow_mut(mc).display_objects.push(callback);
        }

        pub fn render(
            &self,
            smoothing: bool,
            context: &mut RenderContext<'_, 'gc>,
            pixel_snapping: PixelSnapping,
        ) {
            let mut inner_bitmap_data = self.0.borrow_mut(context.gc());
            if inner_bitmap_data.disposed() {
                return;
            }

            // Note - we do a CPU -> GPU sync, but we do *not* do a GPU -> CPU sync
            // (rendering is done on the GPU, so the CPU pixels don't need to be up-to-date).
            inner_bitmap_data.update_dirty_texture(context.renderer);
            let handle = inner_bitmap_data.bitmap_handle(context.renderer);
            // Rendering only needs the GPU texture, so a bitmap that has not
            // touched its CPU copy for a while can release it here.
            if let Some(cold_frames) = cold_cpu_evict_frames() {
                let now = cpu_bitmap_frame();
                inner_bitmap_data.evict_cpu_pixels(now, cold_frames);
            }

            context.commands.render_bitmap(
                handle,
                context.transform_stack.transform(),
                smoothing,
                pixel_snapping,
                inner_bitmap_data.full_region(),
            );
        }

        pub fn can_read(&self, read_area: PixelRegion) -> bool {
            match self.0.borrow().dirty_state {
                DirtyState::GpuModified(_, area) | DirtyState::ReadbackFailed(area, _) => !area.intersects(read_area),
                _ => true,
            }
        }

        #[cfg(feature = "egui")]
        pub fn debug_sync_status(&self) -> std::borrow::Cow<'static, str> {
            match self.0.borrow().dirty_state {
                DirtyState::Clean => std::borrow::Cow::Borrowed("Clean"),
                DirtyState::CpuModified(area) => std::borrow::Cow::Owned(format!(
                    "CPU modified from {}, {} to {}, {}",
                    area.x_min, area.y_min, area.x_max, area.y_max
                )),
                DirtyState::GpuModified(_, area) => std::borrow::Cow::Owned(format!(
                    "GPU modified from {}, {} to {}, {}",
                    area.x_min, area.y_min, area.x_max, area.y_max
                )),
                DirtyState::ReadbackFailed(_, _) => std::borrow::Cow::Borrowed("Readback failed"),
            }
        }

        pub fn is_point_in_bounds(&self, x: i32, y: i32) -> bool {
            x >= 0 && x < self.width() as i32 && y >= 0 && y < self.height() as i32
        }

        pub fn ptr_eq(&self, other: BitmapRawDataWrapper<'gc>) -> bool {
            Gc::ptr_eq(self.0, other.0)
        }
    }
}

pub use wrapper::BitmapRawDataWrapper;

impl std::fmt::Debug for BitmapRawData<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BitmapRawData")
            .field("dirty_state", &self.dirty_state)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("transparency", &self.transparency)
            .field("disposed", &self.disposed)
            .field("bitmap_handle", &self.bitmap_handle)
            .finish()
    }
}

impl<'gc> BitmapRawData<'gc> {
    pub fn new(width: u32, height: u32, transparency: bool, fill_color: u32) -> Self {
        Self {
            pixels: TrackedPixels::new(vec![
                Color::bgra_u32(fill_color).to_premultiplied_alpha(transparency);
                width as usize * height as usize
            ]),
            width,
            height,
            transparency,
            disposed: false,
            bitmap_handle: None,
            avm2_object: None,
            display_objects: vec![],
            dirty_state: DirtyState::Clean,
            last_cpu_access_frame: Cell::new(0),
            cpu_pixels_evicted: false,
            #[cfg(feature = "egui")]
            egui_texture: Default::default(),
        }
    }

    pub fn new_with_pixels(
        width: u32,
        height: u32,
        transparency: bool,
        pixels: Vec<Color>,
    ) -> Self {
        Self {
            pixels: TrackedPixels::new(pixels),
            width,
            height,
            transparency,
            bitmap_handle: None,
            avm2_object: None,
            disposed: false,
            dirty_state: DirtyState::Clean,
            last_cpu_access_frame: Cell::new(0),
            cpu_pixels_evicted: false,
            display_objects: vec![],
            #[cfg(feature = "egui")]
            egui_texture: Default::default(),
        }
    }

    pub fn disposed(&self) -> bool {
        self.disposed
    }

    pub fn dispose(&mut self) {
        self.width = 0;
        self.height = 0;
        self.pixels = TrackedPixels::new(Vec::new()); // free the CPU pixel buffer
        // The buffer is already gone, so there is nothing left for eviction to
        // release and nothing for `dispose` to double-count.
        self.cpu_pixels_evicted = false;
        self.bitmap_handle = None;
        // There's no longer a handle to update
        self.dirty_state = DirtyState::Clean;
        self.disposed = true;
    }

    pub fn try_bitmap_handle(
        &mut self,
        renderer: &mut dyn RenderBackend,
    ) -> Result<BitmapHandle, ruffle_render::error::Error> {
        if let Some(ref handle) = self.bitmap_handle {
            return Ok(handle.clone());
        }

        let bitmap = Bitmap::new(
            self.width(),
            self.height(),
            BitmapFormat::Rgba,
            self.pixels_rgba(),
        );
        let bitmap_handle = renderer.register_bitmap(bitmap);
        if let Ok(ref handle) = bitmap_handle {
            self.dirty_state = DirtyState::Clean;
            self.bitmap_handle = Some(handle.clone());
        }
        bitmap_handle
    }

    pub fn bitmap_handle(&mut self, renderer: &mut dyn RenderBackend) -> BitmapHandle {
        self.try_bitmap_handle(renderer)
            .expect("Failed to register bitmap")
    }

    pub fn transparency(&self) -> bool {
        self.transparency
    }

    pub fn dirty_state(&self) -> &DirtyState {
        &self.dirty_state
    }

    pub fn set_gpu_dirty(
        &mut self,
        gc_context: &Mutation<'gc>,
        sync_handle: Box<dyn SyncHandle>,
        region: PixelRegion,
    ) {
        self.dirty_state = DirtyState::GpuModified(sync_handle, region);
        self.inform_display_objects(gc_context);
    }

    pub fn set_cpu_dirty(&mut self, gc_context: &Mutation<'gc>, region: PixelRegion) {
        self.touch_cpu_pixels();
        debug_assert!(region.x_max <= self.width);
        debug_assert!(region.y_max <= self.height);

        #[cfg(feature = "egui")]
        self.egui_texture.borrow_mut().take();

        let inform_changes = match &mut self.dirty_state {
            DirtyState::CpuModified(old_region) => {
                old_region.union(region);
                false
            }
            DirtyState::Clean => {
                self.dirty_state = DirtyState::CpuModified(region);
                true
            }
            DirtyState::GpuModified(_, _) => {
                panic!("Attempted to modify CPU dirty state while GPU sync is in progress!")
            }
            DirtyState::ReadbackFailed(_, cpu_modified) => {
                if let Some(old) = cpu_modified { old.union(region); } else { *cpu_modified = Some(region); }
                true
            }
        };
        if inform_changes {
            self.inform_display_objects(gc_context);
        }
    }

    pub fn pixels(&self) -> &[Color] {
        // `&self` accessor: refresh via the interior-mutable timestamp
        // (the same write `touch_cpu_pixels` performs through `&mut self`).
        self.last_cpu_access_frame.set(cpu_bitmap_frame());
        &self.pixels
    }

    pub fn pixels_rgba(&self) -> &[u8] {
        self.last_cpu_access_frame.set(cpu_bitmap_frame());
        Color::slice_as_rgba(&self.pixels)
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn full_region(&self) -> PixelRegion {
        PixelRegion::for_whole_size(self.width(), self.height())
    }

    /// Marks a CPU-side pixel access, resetting the cold-eviction timer.
    pub fn touch_cpu_pixels(&mut self) {
        self.last_cpu_access_frame.set(cpu_bitmap_frame());
    }

    /// Bytes currently held by the CPU pixel buffer.
    fn cpu_pixel_bytes(&self) -> u64 {
        (self.pixels.capacity() * std::mem::size_of::<Color>()) as u64
    }

    /// Whether the CPU pixel copy can be released without losing any data.
    ///
    /// Only bitmaps that are attached to a display object (so the GPU texture is
    /// kept alive by the render list), that never served as a draw target, whose
    /// GPU texture is up to date, and that have not been touched on the CPU for
    /// a while qualify.
    fn can_evict_cpu_pixels(&self, now: u64, cold_frames: u64) -> bool {
        !self.cpu_pixels_evicted
            && !self.disposed
            && self.width > 0
            && self.height > 0
            && self.bitmap_handle.is_some()
            && matches!(self.dirty_state, DirtyState::Clean)
            && self.cpu_pixel_bytes() >= MIN_EVICT_CPU_BITMAP_BYTES
            && now.saturating_sub(self.last_cpu_access_frame.get()) >= cold_frames
    }

    /// Releases the CPU pixel buffer of a cold bitmap, returning the freed bytes.
    pub fn evict_cpu_pixels(&mut self, now: u64, cold_frames: u64) -> u64 {
        if !self.can_evict_cpu_pixels(now, cold_frames) {
            return 0;
        }
        let bytes = self.cpu_pixel_bytes();
        self.pixels.clear_and_shrink();
        self.cpu_pixels_evicted = true;
        #[cfg(feature = "egui")]
        self.egui_texture.borrow_mut().take();
        EVICTED_CPU_BITMAPS.fetch_add(1, Ordering::Relaxed);
        EVICTED_CPU_BITMAP_BYTES.fetch_add(bytes, Ordering::Relaxed);
        bytes
    }

    /// Allocates an empty CPU buffer when the pixels were evicted, so callers
    /// that cannot reach the renderer never index out of bounds.
    fn ensure_cpu_pixels_buffer(&mut self) {
        if !self.cpu_pixels_evicted {
            return;
        }
        self.pixels = TrackedPixels::new(vec![
            Color::bgra_u32(0);
            self.width as usize * self.height as usize
        ]);
        self.cpu_pixels_evicted = false;
    }

    /// Rebuilds the CPU pixel buffer from the GPU texture.
    ///
    /// The GPU texture is authoritative for evicted bitmaps, so this is a
    /// lossless restore. Returns `true` when a restore was performed.
    pub fn restore_cpu_pixels(&mut self, renderer: &mut dyn RenderBackend) -> bool {
        if !self.cpu_pixels_evicted {
            return false;
        }
        let width = self.width;
        let height = self.height;
        self.ensure_cpu_pixels_buffer();
        self.last_cpu_access_frame.set(cpu_bitmap_frame());

        let Some(handle) = self.bitmap_handle.clone() else {
            return true;
        };
        let mut captured: Option<(Vec<u8>, u32)> = None;
        let ok = renderer
            .readback_bitmap(&handle, &mut |buffer, pitch| {
                captured = Some((buffer.to_vec(), pitch));
            })
            .is_ok();
        let good = captured.filter(|(bytes, pitch)| {
            u64::from(*pitch) >= u64::from(width) * 4
                && u64::from(*pitch) * u64::from(height) <= bytes.len() as u64
        });
        if let Some((buffer, pitch)) = good {
            if ok {
                let full = PixelRegion::for_whole_size(width, height);
                copy_pixels_to_bitmapdata(self, &buffer, pitch, full);
                self.dirty_state = DirtyState::Clean;
                return true;
            }
        }
        // Readback is unavailable (for example an offline backend). Retry on the
        // next sync instead of panicking or returning stale-looking pixels.
        tracing::warn!("Failed to restore evicted BitmapData pixels from the GPU");
        self.dirty_state = DirtyState::ReadbackFailed(PixelRegion::for_whole_size(width, height), None);
        true
    }

    pub fn is_point_in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && x < self.width() as i32 && y >= 0 && y < self.height() as i32
    }

    #[inline]
    pub fn set_pixel32_raw(&mut self, x: u32, y: u32, color: Color) {
        self.pixels[(x + y * self.width) as usize] = color;
    }

    #[inline]
    pub fn set_pixel32_row_raw(&mut self, x1: u32, x2: u32, y: u32, color: Color) {
        let p1 = (x1 + y * self.width) as usize;
        let p2 = (x2 + y * self.width) as usize;
        let slice = &mut self.pixels[p1..p2];
        slice.fill(color);
    }

    #[inline]
    pub fn fill(&mut self, color: Color) {
        self.pixels.fill(color);
    }

    #[inline]
    pub fn get_pixel32_raw(&self, x: u32, y: u32) -> Color {
        self.pixels[(x + y * self.width()) as usize]
    }

    pub fn raw_pixels_mut(&mut self) -> BitmapPixelsMut<'_> {
        let old_capacity = self.pixels.capacity();
        BitmapPixelsMut { pixels: &mut self.pixels, old_capacity }
    }

    pub fn raw_pixels(&self) -> &[Color] {
        &self.pixels
    }

    // Updates the data stored with our `BitmapHandle` if this `BitmapRawData`
    // is dirty
    pub fn update_dirty_texture(&mut self, renderer: &mut dyn RenderBackend) {
        let handle = self.bitmap_handle(renderer);
        match &self.dirty_state {
            DirtyState::CpuModified(region) => {
                if let Err(e) = renderer.update_texture(
                    &handle,
                    Bitmap::new(
                        self.width(),
                        self.height(),
                        BitmapFormat::Rgba,
                        self.pixels_rgba(),
                    ),
                    *region,
                ) {
                    tracing::error!("Failed to update dirty bitmap {:?}: {:?}", handle, e);
                }
                self.dirty_state = DirtyState::Clean
            }
            DirtyState::ReadbackFailed(bounds, Some(region)) => {
                let bounds = *bounds;
                let region = *region;
                match renderer.update_texture(
                    &handle,
                    Bitmap::new(self.width(), self.height(), BitmapFormat::Rgba, self.pixels_rgba()),
                    region,
                ) {
                    Ok(()) => self.dirty_state = DirtyState::ReadbackFailed(bounds, None),
                    Err(error) => tracing::warn!("Failed to upload BitmapData after readback failure: {error}"),
                }
            }
            DirtyState::Clean | DirtyState::GpuModified(_, _) | DirtyState::ReadbackFailed(_, None) => {}
        }
    }

    fn inform_display_objects(&self, gc_context: &Mutation<'gc>) {
        for object in &self.display_objects {
            if let Some(object) = object.upgrade(gc_context) {
                object.invalidate_cached_bitmap();
            }
        }
    }

    pub fn object2(&self) -> Option<BitmapDataObject<'gc>> {
        self.avm2_object
    }

    pub fn init_object2(&mut self, object: BitmapDataObject<'gc>) {
        self.avm2_object = Some(object);
    }
}

pub enum IBitmapDrawable<'gc> {
    BitmapData(BitmapData<'gc>),
    DisplayObject(DisplayObject<'gc>),
}

impl IBitmapDrawable<'_> {
    pub fn bounds(&self) -> Rectangle<Twips> {
        match self {
            IBitmapDrawable::BitmapData(bmd) => Rectangle {
                x_min: Twips::ZERO,
                x_max: Twips::from_pixels(bmd.width() as f64),
                y_min: Twips::ZERO,
                y_max: Twips::from_pixels(bmd.height() as f64),
            },
            IBitmapDrawable::DisplayObject(o) => o.bounds(BoundsMode::Engine),
        }
    }
}

#[instrument(level = "debug", skip_all)]
fn copy_pixels_to_bitmapdata(
    write: &mut BitmapRawData,
    buffer: &[u8],
    buffer_width: u32,
    area: PixelRegion,
) {
    let buffer_width_pixels = buffer_width / 4;

    // Color is four RGBA bytes, with no padding. Check the complete region first;
    // otherwise retain the original per-pixel indexing and failure behavior.
    if write.transparency()
        && area.x_min < area.x_max
        && area.y_min < area.y_max
        && area.x_max <= write.width()
        && area.y_max <= write.height()
    {
        let row_pixels = area.x_max - area.x_min;
        let source_end = (area.y_max - area.y_min - 1)
            .checked_mul(buffer_width_pixels)
            .and_then(|n| n.checked_add(row_pixels - 1))
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_mul(4))
            .and_then(|n| n.checked_add(4));
        let destination_end = (area.y_max - 1)
            .checked_mul(write.width())
            .and_then(|n| n.checked_add(area.x_max - 1))
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_add(1));

        if let (Some(source_end), Some(destination_end)) = (source_end, destination_end) {
            if source_end <= buffer.len() && destination_end <= write.raw_pixels().len() {
                let bitmap_width = write.width();
                let row_bytes = row_pixels as usize * 4;
                let mut pixels = write.raw_pixels_mut();
                let destination: &mut [u8] = bytemuck::cast_slice_mut(&mut pixels);
                for y in area.y_min..area.y_max {
                    let src = ((y - area.y_min) * buffer_width_pixels) as usize * 4;
                    let dst = (area.x_min + y * bitmap_width) as usize * 4;
                    destination[dst..dst + row_bytes]
                        .copy_from_slice(&buffer[src..src + row_bytes]);
                }
                return;
            }
        }
    }

    for y in area.y_min..area.y_max {
        for x in area.x_min..area.x_max {
            // note: this order of conversions helps llvm realize the index is 4-byte-aligned
            let ind = (((x - area.x_min) + (y - area.y_min) * buffer_width_pixels) as usize) * 4;

            // TODO(mid): optimize this A LOT
            let r = buffer[ind];
            let g = buffer[ind + 1usize];
            let b = buffer[ind + 2usize];
            let a = if write.transparency() {
                buffer[ind + 3usize]
            } else {
                255
            };

            let nc = Color::rgba(r, g, b, a);

            // Ignore the original color entirely - the blending (including alpha)
            // was done by the renderer when it wrote over the previous texture contents.
            write.set_pixel32_raw(x, y, nc);
        }
    }
}

#[cfg(test)]
mod readback_tests {
    use super::{BitmapRawData, Color, PixelRegion, copy_pixels_to_bitmapdata};

    #[test]
    fn clear_and_shrink_accounts_for_freed_capacity() {
        use super::TrackedPixels;
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let mut pixels = TrackedPixels::with_counter(vec![Color::default(); 16], &COUNTER);
        let bytes = pixels.capacity() as u64 * 4;
        assert_eq!(COUNTER.load(Ordering::Relaxed), bytes);
        pixels.clear_and_shrink();
        assert_eq!(pixels.capacity(), 0);
        assert_eq!(COUNTER.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn cold_eviction_skips_bitmaps_without_a_gpu_texture() {
        use super::BitmapData;
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};
        let arena = Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 64, 64, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions {
                width: 64,
                height: 64,
                scale_factor: 1.0,
            });
            let data = bitmap.sync(&mut renderer);
            let mut write = data.borrow_mut(mc);
            write.last_cpu_access_frame.set(0);
            // No `bitmap_handle` yet, so the ownership predicate must reject it.
            assert_eq!(write.evict_cpu_pixels(1_000_000, 600), 0);
            assert!(!write.cpu_pixels_evicted);
        });
    }

    #[test]
    fn cold_eviction_releases_cpu_pixels_and_dispose_does_not_underflow() {
        use super::{BitmapData, evicted_cpu_bitmaps, live_cpu_bitmap_bytes};
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};
        let arena = Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 64, 64, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions {
                width: 64,
                height: 64,
                scale_factor: 1.0,
            });
            let _handle = bitmap.bitmap_handle(mc, &mut renderer);
            let before = live_cpu_bitmap_bytes();
            assert!(before > 0);
            let evicted_before = evicted_cpu_bitmaps();
            {
                let data = bitmap.sync(&mut renderer);
                let mut write = data.borrow_mut(mc);
                write.last_cpu_access_frame.set(0);
                let freed = write.evict_cpu_pixels(u64::MAX / 2, 600);
                assert_eq!(freed, 64 * 64 * 4);
                assert!(write.cpu_pixels_evicted);
            }
            assert_eq!(live_cpu_bitmap_bytes(), before - 64 * 64 * 4);
            assert_eq!(evicted_cpu_bitmaps(), evicted_before + 1);
            // Disposing an already-evicted bitmap must not subtract twice.
            bitmap.dispose(mc);
            assert_eq!(live_cpu_bitmap_bytes(), before - 64 * 64 * 4);
        });
    }

    #[test]
    fn overwrite_draw_target_becomes_evictable_after_cooling() {
        use super::{BitmapData, cpu_bitmap_frame};
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};
        let arena = Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 64, 64, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions {
                width: 64,
                height: 64,
                scale_factor: 1.0,
            });
            let _handle = bitmap.bitmap_handle(mc, &mut renderer);
            {
                let (data, _) = bitmap.overwrite_cpu_pixels_from_gpu(mc);
                drop(data);
            }
            let data = bitmap.sync(&mut renderer);
            let mut write = data.borrow_mut(mc);
            let last = write.last_cpu_access_frame.get();
            assert_ne!(last, u64::MAX);
            assert!(cpu_bitmap_frame().saturating_sub(last) < 600);
            assert_eq!(write.evict_cpu_pixels(last + 600, 600), 64 * 64 * 4);
            assert!(write.cpu_pixels_evicted);
        });
    }

    #[test]
    fn active_cpu_access_refreshes_cold_eviction_timer() {
        use super::{BitmapData, cpu_bitmap_frame, note_cpu_bitmap_frame};
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};
        let arena = Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 64, 64, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions {
                width: 64,
                height: 64,
                scale_factor: 1.0,
            });
            let _handle = bitmap.bitmap_handle(mc, &mut renderer);

            // sync() refreshes the timestamp.
            {
                let data = bitmap.sync(&mut renderer);
                let mut write = data.borrow_mut(mc);
                write.last_cpu_access_frame.set(0);
            }
            note_cpu_bitmap_frame();
            {
                let data = bitmap.sync(&mut renderer);
                let write = data.borrow();
                assert_eq!(write.last_cpu_access_frame.get(), cpu_bitmap_frame());
                assert!(cpu_bitmap_frame() > 0);
                drop(write);
                let mut write = data.borrow_mut(mc);
                assert_eq!(write.evict_cpu_pixels(cpu_bitmap_frame() + 599, 600), 0);
                assert!(!write.cpu_pixels_evicted);
            }

            // read_area() refreshes the timestamp through &self.
            {
                let data = bitmap.sync(&mut renderer);
                data.borrow_mut(mc).last_cpu_access_frame.set(0);
            }
            note_cpu_bitmap_frame();
            {
                let read = bitmap.read_area(PixelRegion::for_whole_size(64, 64), &mut renderer);
                assert_eq!(read.last_cpu_access_frame.get(), cpu_bitmap_frame());
                drop(read);
                let data = bitmap.sync(&mut renderer);
                let mut write = data.borrow_mut(mc);
                assert_eq!(write.evict_cpu_pixels(cpu_bitmap_frame() + 599, 600), 0);
                assert!(!write.cpu_pixels_evicted);
            }

            // pixels()/pixels_rgba() refresh the timestamp.
            {
                let data = bitmap.sync(&mut renderer);
                data.borrow_mut(mc).last_cpu_access_frame.set(0);
                note_cpu_bitmap_frame();
                {
                    let read = data.borrow();
                    assert_eq!(read.pixels().len(), 64 * 64);
                    assert_eq!(read.last_cpu_access_frame.get(), cpu_bitmap_frame());
                }
                data.borrow_mut(mc).last_cpu_access_frame.set(0);
                note_cpu_bitmap_frame();
                {
                    let read = data.borrow();
                    assert_eq!(read.pixels_rgba().len(), 64 * 64 * 4);
                    assert_eq!(read.last_cpu_access_frame.get(), cpu_bitmap_frame());
                }
                let mut write = data.borrow_mut(mc);
                assert_eq!(write.evict_cpu_pixels(cpu_bitmap_frame() + 599, 600), 0);
                assert!(!write.cpu_pixels_evicted);
            }
        });
    }

    #[test]
    fn reading_after_eviction_restores_without_panicking() {
        use super::BitmapData;
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};
        let arena = Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 64, 64, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions {
                width: 64,
                height: 64,
                scale_factor: 1.0,
            });
            let _handle = bitmap.bitmap_handle(mc, &mut renderer);
            {
                let data = bitmap.sync(&mut renderer);
                let mut write = data.borrow_mut(mc);
                write.last_cpu_access_frame.set(0);
                write.evict_cpu_pixels(u64::MAX / 2, 600);
            }
            // The null backend cannot read back, so this exercises the graceful
            // fallback instead of a panic or an out-of-bounds read.
            let restored = bitmap.read_pixel32(0, 0, &mut renderer);
            assert!(restored.is_some());
        });
    }

    #[test]
    fn tracked_pixel_capacity_follows_clone_resize_and_drop() {
        use super::{BitmapPixelsMut, TrackedPixels};
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let mut pixels = TrackedPixels::with_counter(vec![Color::default(); 4], &COUNTER);
        let first = pixels.capacity() as u64 * 4;
        assert_eq!(COUNTER.load(Ordering::Relaxed), first);
        let clone = pixels.clone();
        let second = clone.capacity() as u64 * 4;
        assert_eq!(COUNTER.load(Ordering::Relaxed), first + second);
        let old_capacity = pixels.capacity();
        { let mut guard = BitmapPixelsMut { pixels: &mut pixels, old_capacity }; guard.resize(64, Color::default()); }
        assert_eq!(COUNTER.load(Ordering::Relaxed), pixels.capacity() as u64 * 4 + second);
        drop(clone);
        drop(pixels);
        assert_eq!(COUNTER.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn failed_readback_keeps_dirty_state_and_can_retry() {
        use super::{BitmapData, DirtyState};
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};
        use ruffle_render::bitmap::SyncHandle;
        #[derive(Debug)]
        struct FailedSync;
        impl SyncHandle for FailedSync {}
        let arena = Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 1, 1, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions { width: 1, height: 1, scale_factor: 1.0 });
            bitmap.sync(&mut renderer).borrow_mut(mc).set_gpu_dirty(mc, Box::new(FailedSync), PixelRegion::for_whole_size(1, 1));
            let result = bitmap.sync(&mut renderer);
            assert!(matches!(result.borrow().dirty_state(), DirtyState::ReadbackFailed(_, _)));
            let result = bitmap.sync(&mut renderer);
            assert!(matches!(result.borrow().dirty_state(), DirtyState::ReadbackFailed(_, _)));
        });
    }

    #[test]
    fn read_pixel32_rejects_out_of_bounds_and_disposed_bitmaps() {
        use super::BitmapData;
        use gc_arena::{Arena, Rootable};
        use ruffle_render::backend::{ViewportDimensions, null::NullRenderer};

        let arena =
            Arena::<Rootable![BitmapData<'_>]>::new(|mc| BitmapData::new(mc, 2, 2, true, 0));
        arena.mutate(|mc, bitmap| {
            let mut renderer = NullRenderer::new(ViewportDimensions {
                width: 2,
                height: 2,
                scale_factor: 1.0,
            });

            {
                let data = bitmap.sync(&mut renderer);
                let mut write = data.borrow_mut(mc);
                write.set_pixel32_raw(0, 0, Color::rgba(255, 0, 0, 255));
                write.set_pixel32_raw(1, 1, Color::rgba(0, 64, 0, 128));
            }

            // The raw (premultiplied) color comes back unchanged, along with the
            // bitmap's transparency flag.
            let (color, transparency) = bitmap
                .read_pixel32(0, 0, &mut renderer)
                .expect("(0, 0) is inside the bitmap");
            assert_eq!(color, Color::rgba(255, 0, 0, 255));
            assert!(transparency);

            let (color, _) = bitmap
                .read_pixel32(1, 1, &mut renderer)
                .expect("(1, 1) is inside the bitmap");
            assert_eq!(color, Color::rgba(0, 64, 0, 128));

            // Out-of-bounds reads report `None` rather than panicking; the pixel
            // getters turn that into 0.
            assert!(bitmap.read_pixel32(2, 0, &mut renderer).is_none());
            assert!(bitmap.read_pixel32(0, 2, &mut renderer).is_none());
            assert!(
                bitmap
                    .read_pixel32(u32::MAX, u32::MAX, &mut renderer)
                    .is_none()
            );

            // Disposing frees the pixels and resets the size, so every read misses.
            bitmap.dispose(mc);
            assert!(bitmap.read_pixel32(0, 0, &mut renderer).is_none());
        });
    }

    // The pre-optimization implementation, retained as an independent oracle.
    fn reference_copy(
        write: &mut BitmapRawData,
        buffer: &[u8],
        buffer_width: u32,
        area: PixelRegion,
    ) {
        let buffer_width_pixels = buffer_width / 4;
        for y in area.y_min..area.y_max {
            for x in area.x_min..area.x_max {
                let ind =
                    (((x - area.x_min) + (y - area.y_min) * buffer_width_pixels) as usize) * 4;
                let a = if write.transparency() {
                    buffer[ind + 3]
                } else {
                    255
                };
                let color = Color::rgba(buffer[ind], buffer[ind + 1], buffer[ind + 2], a);
                write.set_pixel32_raw(x, y, color);
            }
        }
    }

    #[test]
    fn padded_readback_matches_reference_and_preserves_other_pixels() {
        assert_eq!(std::mem::size_of::<Color>(), 4);

        for width in [1u32, 63, 64, 65] {
            let height = 4;
            let bitmap_width = width + 7;
            let bitmap_height = height + 5;
            let area = PixelRegion::for_region(3, 2, width, height);
            let stride = (width * 4 + 255) & !255;
            let mut buffer = vec![0xa5; (stride * height) as usize];

            for y in 0..height {
                for x in 0..width {
                    let alpha = [0u8, 1, 32, 127, 192, 254, 255][((x + 3 * y) % 7) as usize];
                    let premultiply =
                        |channel: u32| ((channel * u32::from(alpha) + 127) / 255) as u8;
                    let i = (y * stride + x * 4) as usize;
                    buffer[i..i + 4].copy_from_slice(&[
                        premultiply((x * 37 + y * 11 + 7) % 256),
                        premultiply((x * 19 + y * 41 + 31) % 256),
                        premultiply((x * 13 + y * 29 + 53) % 256),
                        alpha,
                    ]);
                }
            }

            let original: Vec<_> = (0..bitmap_width * bitmap_height)
                .map(|i| {
                    Color::rgba(
                        (i * 17) as u8,
                        (i * 29) as u8,
                        (i * 43) as u8,
                        (i * 61) as u8,
                    )
                })
                .collect();
            for transparency in [true, false] {
                let mut expected = BitmapRawData::new_with_pixels(
                    bitmap_width,
                    bitmap_height,
                    transparency,
                    original.clone(),
                );
                let mut actual = BitmapRawData::new_with_pixels(
                    bitmap_width,
                    bitmap_height,
                    transparency,
                    original.clone(),
                );

                reference_copy(&mut expected, &buffer, stride, area);
                copy_pixels_to_bitmapdata(&mut actual, &buffer, stride, area);
                assert_eq!(
                    actual.raw_pixels(),
                    expected.raw_pixels(),
                    "width={width}, transparent={transparency}"
                );

                for y in 0..bitmap_height {
                    for x in 0..bitmap_width {
                        let pixel = actual.get_pixel32_raw(x, y);
                        if x < area.x_min || x >= area.x_max || y < area.y_min || y >= area.y_max {
                            assert_eq!(pixel, original[(x + y * bitmap_width) as usize]);
                        } else if !transparency {
                            assert_eq!(pixel.alpha(), 255);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn non_multiple_of_four_stride_matches_reference() {
        let area = PixelRegion::for_region(1, 1, 3, 2);
        let buffer: Vec<u8> = (0..24).collect();
        let mut expected = BitmapRawData::new(5, 4, true, 0);
        let mut actual = BitmapRawData::new(5, 4, true, 0);
        reference_copy(&mut expected, &buffer, 15, area);
        copy_pixels_to_bitmapdata(&mut actual, &buffer, 15, area);
        assert_eq!(actual.raw_pixels(), expected.raw_pixels());
    }

    #[test]
    fn incomplete_readback_preserves_original_partial_write() {
        let area = PixelRegion::for_region(1, 1, 3, 2);
        let buffer: Vec<u8> = (0..20).collect();
        for transparency in [true, false] {
            let mut expected = BitmapRawData::new(6, 4, transparency, 0x12345678);
            let mut actual = BitmapRawData::new(6, 4, transparency, 0x12345678);
            let old_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                reference_copy(&mut expected, &buffer, 12, area)
            }));
            let new_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                copy_pixels_to_bitmapdata(&mut actual, &buffer, 12, area)
            }));
            assert!(old_result.is_err());
            assert!(new_result.is_err());
            assert_eq!(actual.raw_pixels(), expected.raw_pixels());
        }
    }

    #[test]
    fn out_of_bounds_x_keeps_original_linear_indexing() {
        let area = PixelRegion::for_region(3, 0, 3, 1);
        let buffer: Vec<u8> = (0..12).collect();
        let mut expected = BitmapRawData::new(4, 3, true, 0);
        let mut actual = BitmapRawData::new(4, 3, true, 0);
        reference_copy(&mut expected, &buffer, 12, area);
        copy_pixels_to_bitmapdata(&mut actual, &buffer, 12, area);
        assert_eq!(actual.raw_pixels(), expected.raw_pixels());
    }
}

#[derive(Copy, Clone, Debug)]
pub enum ThresholdOperation {
    Equals,
    NotEquals,
    LessThan,
    LessThanOrEquals,
    GreaterThan,
    GreaterThanOrEquals,
}

impl ThresholdOperation {
    pub fn from_wstr(str: &WStr) -> Option<Self> {
        if str == b"==" {
            Some(Self::Equals)
        } else if str == b"!=" {
            Some(Self::NotEquals)
        } else if str == b"<" {
            Some(Self::LessThan)
        } else if str == b"<=" {
            Some(Self::LessThanOrEquals)
        } else if str == b">" {
            Some(Self::GreaterThan)
        } else if str == b">=" {
            Some(Self::GreaterThanOrEquals)
        } else {
            None
        }
    }

    pub fn matches(&self, value: u32, masked_threshold: u32) -> bool {
        match self {
            ThresholdOperation::Equals => value == masked_threshold,
            ThresholdOperation::NotEquals => value != masked_threshold,
            ThresholdOperation::LessThan => value < masked_threshold,
            ThresholdOperation::LessThanOrEquals => value <= masked_threshold,
            ThresholdOperation::GreaterThan => value > masked_threshold,
            ThresholdOperation::GreaterThanOrEquals => value >= masked_threshold,
        }
    }
}
