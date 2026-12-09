use crate::avm1::Object as Avm1Object;
use crate::avm2::{
    Activation as Avm2Activation, Avm2, ClassObject as Avm2ClassObject,
    StageObject as Avm2StageObject,
};
use crate::context::{RenderContext, UpdateContext};
use crate::display_object::{BoundsMode, DisplayObjectBase};
use crate::drawing::Drawing;
use crate::library::MovieLibrarySource;
use crate::prelude::*;
use crate::tag_utils::{SwfMovie, SwfSlice};
use crate::tessellation_cache::TessellationCache;
use crate::vminterface::Instantiator;
use core::fmt;
use gc_arena::barrier::unlock;
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_common::utils::HasPrefixField;
use ruffle_render::backend::ShapeHandle;
use ruffle_render::commands::CommandHandler;
use std::cell::{Cell, OnceCell, RefCell, RefMut};

#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct Graphic<'gc>(Gc<'gc, GraphicData<'gc>>);

impl fmt::Debug for Graphic<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Graphic")
            .field("ptr", &Gc::as_ptr(self.0))
            .finish()
    }
}

#[derive(Clone, Collect, HasPrefixField)]
#[collect(no_drop)]
#[repr(C, align(8))]
pub struct GraphicData<'gc> {
    base: DisplayObjectBase<'gc>,
    shared: Lock<Gc<'gc, GraphicShared<'gc>>>,
    class: Lock<Option<Avm2ClassObject<'gc>>>,
    avm2_object: Lock<Option<Avm2StageObject<'gc>>>,
    /// This is lazily allocated on demand, to make `GraphicData` smaller in the common case.
    #[collect(require_static)]
    drawing: OnceCell<Box<RefCell<Drawing>>>,
}

impl<'gc> Graphic<'gc> {
    /// Construct a `Graphic` from it's associated `Shape` tag.
    ///
    /// The decoded `swf::Shape` is always retained; use
    /// [`Graphic::from_swf_tag_with_source`] to let a cold shape drop its decoded form.
    pub fn from_swf_tag(
        context: &mut UpdateContext<'gc>,
        swf_shape: swf::Shape,
        movie: SwfMovie<'gc>,
    ) -> Self {
        Self::from_swf_tag_inner(context, swf_shape, movie, None)
    }

    /// Construct a `Graphic` that can drop and later re-parse its decoded `swf::Shape`.
    ///
    /// `source` is the raw `DefineShape` tag body as narrowed by `decode_tags`, which
    /// re-parses bit-identically on demand. The decoded AST starts out dropped, so a shape
    /// that is never drawn costs zero decoded bytes for its whole lifetime.
    pub fn from_swf_tag_with_source(
        context: &mut UpdateContext<'gc>,
        swf_shape: swf::Shape,
        movie: SwfMovie<'gc>,
        source: SwfSlice,
        shape_version: u8,
    ) -> Self {
        let shape_source = Some(ShapeSource {
            slice: source,
            shape_version,
        });
        Self::from_swf_tag_inner(context, swf_shape, movie, shape_source)
    }

    fn from_swf_tag_inner(
        context: &mut UpdateContext<'gc>,
        swf_shape: swf::Shape,
        movie: SwfMovie<'gc>,
        shape_source: Option<ShapeSource>,
    ) -> Self {
        // Computed once so `is_empty()` never has to re-parse the shape.
        let is_empty = swf_shape.shape.is_empty();
        let id = swf_shape.id;
        let shape_bounds = swf_shape.shape_bounds;
        let edge_bounds = swf_shape.edge_bounds;
        // Lazy shapes start with no decoded AST at all.
        let shape = if shape_source.is_some() {
            None
        } else {
            Some(swf_shape)
        };

        let shared = GraphicShared {
            id,
            shape_bounds,
            edge_bounds,
            is_empty,
            shape: RefCell::new(shape),
            shape_source,
            last_shape_ast_frame: Cell::new(0),
            movie,
            scaled_handle: RefCell::new(TessellationCache::new()),
        };

        Graphic(Gc::new(
            context.gc(),
            GraphicData {
                base: Default::default(),
                shared: Lock::new(Gc::new(context.gc(), shared)),
                class: Lock::new(None),
                avm2_object: Lock::new(None),
                drawing: OnceCell::new(),
            },
        ))
    }

    /// Construct an empty `Graphic`.
    pub fn empty(context: &mut UpdateContext<'gc>) -> Self {
        let shared = GraphicShared {
            id: 0,
            shape_bounds: Default::default(),
            edge_bounds: Default::default(),
            is_empty: true,
            shape: RefCell::new(None),
            shape_source: None,
            last_shape_ast_frame: Cell::new(0),
            movie: *context.root_swf,
            scaled_handle: RefCell::new(TessellationCache::new()),
        };

        Graphic(Gc::new(
            context.gc(),
            GraphicData {
                base: Default::default(),
                shared: Lock::new(Gc::new(context.gc(), shared)),
                class: Lock::new(None),
                avm2_object: Lock::new(None),
                drawing: OnceCell::new(),
            },
        ))
    }

    pub fn instantiate(self, mc: &Mutation<'gc>) -> Self {
        Self(Gc::new(mc, (*self.0).clone()))
    }

    pub fn drawing_mut(&self) -> RefMut<'_, Drawing> {
        self.0.drawing.get_or_init(Default::default).borrow_mut()
    }

    pub fn set_avm2_class(self, mc: &Mutation<'gc>, class: Avm2ClassObject<'gc>) {
        unlock!(Gc::write(mc, self.0), GraphicData, class).set(Some(class));
    }

    /// Whether this shape draws anything, computed without re-parsing the AST.
    pub fn is_empty(self) -> bool {
        self.0.shared.get().is_empty
    }

    /// Drops tessellations and decoded shapes last used before `min_frame`.
    ///
    /// Returns the number of resources released. A decoded `swf::Shape` is only dropped
    /// when this graphic can re-parse it from its retained tag body; the next draw parses
    /// it again on demand.
    pub(crate) fn evict_cold_shapes(self, min_frame: u64) -> usize {
        let shared = self.0.shared.get();
        let mut evicted = shared
            .scaled_handle
            .borrow_mut()
            .evict_older_than(min_frame);

        if shared.shape_source.is_some() {
            evicted += evict_shape_ast(&shared.shape, &shared.last_shape_ast_frame, min_frame);
        }

        evicted
    }

    fn set_shared(self, mc: &Mutation<'gc>, shared: Gc<'gc, GraphicShared<'gc>>) {
        unlock!(Gc::write(mc, self.0), GraphicData, shared).set(shared);
    }

    /// Runs `f` with the decoded shape AST.
    ///
    /// A lazily constructed graphic parses its retained `DefineShape` tag body on the
    /// first use. `frame` is the resource frame of this use, so a shape that stops being
    /// drawn can later be dropped by [`Graphic::evict_cold_shapes`].
    fn with_shape<R>(&self, frame: u64, f: impl FnOnce(&swf::Shape) -> R) -> R {
        let shared = self.0.shared.get();

        if let Some(source) = shared.shape_source.as_ref() {
            ensure_shape_ast(&shared.shape, shared.id, || source.decode());
        }

        read_shape_ast(&shared.shape, &shared.last_shape_ast_frame, frame, f)
    }

    /// Returns the best shape handle for the current scale, tessellating if necessary.
    ///
    /// Shapes are not tessellated when they are defined: the first draw tessellates
    /// at the scale it is drawn at.
    fn get_or_retessellate_handle(
        self,
        context: &mut RenderContext<'_, 'gc>,
        current_scale: f32,
        shape: &swf::Shape,
        frame: u64,
    ) -> ShapeHandle {
        // Since graphics are created from a shared shape, we may be able to reuse a
        // cached tessellation from another instance at a similar scale.
        let shared = self.0.shared.get();

        {
            let mut cache = shared.scaled_handle.borrow_mut();
            if let Some(handle) = cache.find_near_and_touch(current_scale, frame) {
                // Found a cached handle at a similar scale; reuse it.
                return handle;
            }
        }

        // Tessellate at the current scale
        let library = context
            .library
            .library_for_movie(shared.movie, context.gc_context)
            .expect("Graphic's movie has a library");
        let new_handle = context.renderer.register_shape_with_scale(
            shape.into(),
            &MovieLibrarySource { library: &library },
            current_scale,
        );

        {
            let mut cache = shared.scaled_handle.borrow_mut();
            tracing::debug!(
                "Graphic id={} retessellated: new_scale={:.2}, cache_size={}",
                shared.id,
                current_scale,
                cache.len()
            );
            cache.insert(current_scale, new_handle.clone(), frame);
        }

        new_handle
    }
}

impl<'gc> TDisplayObject<'gc> for Graphic<'gc> {
    fn base(self) -> Gc<'gc, DisplayObjectBase<'gc>> {
        HasPrefixField::as_prefix_gc(self.0)
    }

    fn id(self) -> CharacterId {
        self.0.shared.get().id
    }

    fn self_bounds(self, mode: BoundsMode) -> Rectangle<Twips> {
        let include_strokes = mode.includes_strokes();

        if let Some(drawing) = self.0.drawing.get() {
            drawing.borrow().self_bounds(include_strokes)
        } else if include_strokes {
            self.0.shared.get().shape_bounds
        } else {
            self.0.shared.get().edge_bounds
        }
    }

    fn construct_frame(self, context: &mut UpdateContext<'gc>) {
        if self.movie().is_action_script_3() && self.object2().is_none() {
            let class_object = self
                .0
                .class
                .get()
                .unwrap_or_else(|| context.avm2.classes().shape);

            let mut activation = Avm2Activation::from_nothing(context);

            match Avm2StageObject::for_display_object_childless(
                &mut activation,
                self.into(),
                class_object,
            ) {
                Ok(object) => self.set_object2(activation.context, object),
                Err(err) => {
                    Avm2::uncaught_error(
                        &mut activation,
                        Some(self.into()),
                        err,
                        "Error running AVM2 construction for shape",
                    );
                }
            }

            self.on_construction_complete(context);
        }
    }

    fn replace_with(self, context: &mut UpdateContext<'gc>, id: CharacterId) {
        // Static assets like Graphics can replace themselves via a PlaceObject tag with PlaceObjectAction::Replace.
        // This does not create a new instance, but instead swaps out the underlying static data to point to the new art.
        if let Some(new_graphic) = context
            .library
            .library_for_movie_mut(self.movie(), context.gc_context)
            .get_graphic(id)
        {
            self.set_shared(context.gc(), new_graphic.0.shared.get());
        } else {
            tracing::warn!("PlaceObject: expected Graphic at character ID {}", id);
        }
        self.invalidate_cached_bitmap();
    }

    fn render_self(self, context: &mut RenderContext<'_, 'gc>) {
        if !context.is_offscreen
            && !self
                .world_bounds(BoundsMode::Engine)
                .intersects(&context.stage.view_bounds())
        {
            // Off-screen; culled
            return;
        }

        if let Some(drawing) = self.0.drawing.get() {
            drawing.borrow().render(context);
        } else if !self.is_empty() {
            let frame = context.library.resource_frame();
            let transform = context.transform_stack.transform();

            // Calculate the current scale from the transform, to determine if
            // we can reuse a cached tessellation or need to retessellate.
            let matrix = &transform.matrix;
            let scale_x = f32::abs(matrix.a + matrix.c);
            let scale_y = f32::abs(matrix.b + matrix.d);
            let current_scale = ((scale_x * scale_x + scale_y * scale_y) / 2.0).sqrt();

            let handle = self.with_shape(frame, |shape| {
                self.get_or_retessellate_handle(context, current_scale, shape, frame)
            });

            context.commands.render_shape(handle, transform)
        }
    }

    fn hit_test_shape(
        self,
        context: &mut UpdateContext<'gc>,
        point: Point<Twips>,
        options: HitTestOptions,
    ) -> bool {
        // Transform point to local coordinates and test.
        if (!options.contains(HitTestOptions::SKIP_INVISIBLE) || self.visible())
            && self.world_bounds(BoundsMode::Engine).contains(point)
        {
            let Some(local_matrix) = self.global_to_local_matrix() else {
                return false;
            };
            let point = local_matrix * point;
            if let Some(drawing) = self.0.drawing.get() {
                if drawing.borrow().hit_test(point, &local_matrix) {
                    return true;
                }
            } else {
                let frame = context.library.resource_frame();
                return self.with_shape(frame, |shape| {
                    ruffle_render::shape_utils::shape_hit_test(shape, point, &local_matrix)
                });
            }
        }

        false
    }

    fn post_instantiation(
        self,
        context: &mut UpdateContext<'gc>,
        _init_object: Option<Avm1Object<'gc>>,
        _instantiated_by: Instantiator,
        _run_frame: bool,
    ) {
        if self.movie().is_action_script_3() {
            self.set_default_instance_name(context);
        }
    }

    fn movie(self) -> SwfMovie<'gc> {
        self.0.shared.get().movie
    }

    fn object1(self) -> Option<Avm1Object<'gc>> {
        None
    }

    fn object2(self) -> Option<Avm2StageObject<'gc>> {
        self.0.avm2_object.get()
    }

    fn set_object2(self, context: &mut UpdateContext<'gc>, to: Avm2StageObject<'gc>) {
        let mc = context.gc();
        unlock!(Gc::write(mc, self.0), GraphicData, avm2_object).set(Some(to));
    }

    fn as_drawing(&self) -> Option<RefMut<'_, Drawing>> {
        Some(self.drawing_mut())
    }
}

impl<'gc> Graphic<'gc> {
    /// Estimated heap bytes retained by this shape's decoded vector definition.
    ///
    /// The `swf::Shape` record and style arrays are kept around for retessellation,
    /// so they are counted by `Vec` capacity (never understating the allocation)
    /// rather than by the compressed SWF size. A lazily constructed shape that has
    /// never been drawn (or was dropped as cold) retains no decoded bytes at all.
    pub fn shape_cpu_bytes(&self) -> usize {
        self.0.shared.get().shape_cpu_bytes()
    }
}

impl GraphicShared<'_> {
    fn shape_cpu_bytes(&self) -> usize {
        let shape = self.shape.borrow();
        shape.as_ref().map_or(0, shape_cpu_bytes_of)
    }
}

/// Runs `f` against the cached AST, recording the resource frame of this use.
///
/// If no AST is available (a corrupt tag, or an evicted shape that failed to re-parse)
/// `f` receives a shared empty shape so callers never have to handle `None`.
fn read_shape_ast<R>(
    shape: &RefCell<Option<swf::Shape>>,
    last_frame: &Cell<u64>,
    frame: u64,
    f: impl FnOnce(&swf::Shape) -> R,
) -> R {
    let slot = shape.borrow();
    match slot.as_ref() {
        Some(shape) => {
            last_frame.set(frame);
            f(shape)
        }
        None => f(empty_shape()),
    }
}

/// Parses and caches the decoded AST from the retained tag body, if it is missing.
fn ensure_shape_ast(
    shape: &RefCell<Option<swf::Shape>>,
    id: CharacterId,
    decode: impl FnOnce() -> Option<swf::Shape>,
) {
    if shape.borrow().is_some() {
        return;
    }

    match decode() {
        Some(decoded) => *shape.borrow_mut() = Some(decoded),
        None => tracing::warn!("Graphic id={} failed to re-parse its DefineShape tag", id),
    }
}

/// Drops the decoded AST if it was last used before `min_frame`, returning 1 if dropped.
fn evict_shape_ast(
    shape: &RefCell<Option<swf::Shape>>,
    last_frame: &Cell<u64>,
    min_frame: u64,
) -> usize {
    if last_frame.get() >= min_frame {
        return 0;
    }

    usize::from(shape.borrow_mut().take().is_some())
}

/// Decodes a raw `DefineShape` tag body. Used by [`ShapeSource`] and its tests.
fn decode_shape_bytes(bytes: &[u8], swf_version: u8, shape_version: u8) -> Option<swf::Shape> {
    swf::read::Reader::new(bytes, swf_version)
        .read_define_shape(shape_version)
        .ok()
}

/// A shared, empty shape used when a decoded AST is unavailable.
fn empty_shape() -> &'static swf::Shape {
    static EMPTY: std::sync::OnceLock<swf::Shape> = std::sync::OnceLock::new();

    EMPTY.get_or_init(|| swf::Shape {
        version: 32,
        id: 0,
        shape_bounds: Default::default(),
        edge_bounds: Default::default(),
        flags: swf::ShapeFlag::empty(),
        styles: swf::ShapeStyles {
            fill_styles: Vec::new(),
            line_styles: Vec::new(),
        },
        shape: Vec::new(),
    })
}

/// Estimated decoded bytes retained by a single `swf::Shape`.
fn shape_cpu_bytes_of(shape: &swf::Shape) -> usize {
    let mut total = std::mem::size_of::<swf::ShapeRecord>() * shape.shape.capacity()
        + std::mem::size_of::<swf::FillStyle>() * shape.styles.fill_styles.capacity()
        + std::mem::size_of::<swf::LineStyle>() * shape.styles.line_styles.capacity();

    // Style changes own a boxed payload, and may carry an extra set of styles.
    for record in &shape.shape {
        if let swf::ShapeRecord::StyleChange(data) = record {
            total += std::mem::size_of::<swf::StyleChangeData>();
            if let Some(styles) = &data.new_styles {
                total += shape_styles_bytes(styles);
            }
        }
    }

    total + shape_styles_bytes(&shape.styles)
}

fn shape_styles_bytes(styles: &swf::ShapeStyles) -> usize {
    let mut total = std::mem::size_of::<swf::FillStyle>() * styles.fill_styles.capacity()
        + std::mem::size_of::<swf::LineStyle>() * styles.line_styles.capacity();

    for style in &styles.fill_styles {
        total += gradient_bytes(style);
    }
    for style in &styles.line_styles {
        total += gradient_bytes(style.fill_style());
    }

    total
}

/// Bytes retained by gradient stops inside a fill style (0 for solid and bitmap fills).
fn gradient_bytes(style: &swf::FillStyle) -> usize {
    let gradient = match style {
        swf::FillStyle::LinearGradient(gradient) | swf::FillStyle::RadialGradient(gradient) => {
            Some(gradient)
        }
        swf::FillStyle::FocalGradient { gradient, .. } => Some(gradient),
        swf::FillStyle::Color(_) | swf::FillStyle::Bitmap { .. } => None,
    };

    gradient.map_or(0, |gradient| {
        std::mem::size_of::<swf::GradientRecord>() * gradient.records.capacity()
    })
}

/// The retained `DefineShape` tag body that a lazily decoded shape re-parses from.
struct ShapeSource {
    slice: SwfSlice,
    shape_version: u8,
}

impl ShapeSource {
    /// Re-parses the tag body. The bytes are unchanged since the original decode, so the
    /// result is bit-identical to the `swf::Shape` produced while preloading.
    fn decode(&self) -> Option<swf::Shape> {
        decode_shape_bytes(self.slice.data(), self.slice_version(), self.shape_version)
    }

    /// SWF version of the movie owning this slice.
    fn slice_version(&self) -> u8 {
        self.slice.read_from(0).version()
    }
}

/// Data shared between all instances of a Graphic.
#[derive(Collect)]
#[collect(no_drop)]
struct GraphicShared<'gc> {
    movie: SwfMovie<'gc>,
    id: CharacterId,

    /// The decoded shape AST, or `None` while it is deferred/evicted.
    #[collect(require_static)]
    shape: RefCell<Option<swf::Shape>>,

    /// Tag body used to lazily re-parse `shape`; `None` means the AST is never dropped.
    #[collect(require_static)]
    shape_source: Option<ShapeSource>,

    /// Whether the shape draws anything, computed once so `is_empty()` never parses.
    #[collect(require_static)]
    is_empty: bool,

    /// Resource frame of the last time the decoded AST was actually used.
    #[collect(require_static)]
    last_shape_ast_frame: Cell<u64>,

    #[collect(require_static)]
    shape_bounds: Rectangle<Twips>,

    #[collect(require_static)]
    edge_bounds: Rectangle<Twips>,

    #[collect(require_static)]
    scaled_handle: RefCell<TessellationCache>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid, minimal `DefineShape` (version 1) tag body: id 7, zero bounds, no styles,
    /// and an immediate end-of-shape record.
    const MINIMAL_DEFINE_SHAPE: [u8; 7] = [0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

    /// A rectangle whose four twips values are zero, which is what a RECT with
    /// `nbits = 0` decodes to (unlike `Rectangle::default()`, the empty sentinel).
    fn zero_rectangle() -> swf::Rectangle<swf::Twips> {
        swf::Rectangle {
            x_min: swf::Twips::ZERO,
            y_min: swf::Twips::ZERO,
            x_max: swf::Twips::ZERO,
            y_max: swf::Twips::ZERO,
        }
    }

    fn minimal_shape() -> swf::Shape {
        swf::Shape {
            version: 1,
            id: 7,
            shape_bounds: zero_rectangle(),
            edge_bounds: zero_rectangle(),
            flags: swf::ShapeFlag::HAS_NON_SCALING_STROKES,
            styles: swf::ShapeStyles {
                fill_styles: Vec::new(),
                line_styles: Vec::new(),
            },
            shape: Vec::new(),
        }
    }

    /// A shape with two boxed style-change records, so the byte estimate is non-trivial.
    fn styled_shape() -> swf::Shape {
        let mut shape = minimal_shape();
        shape.shape = vec![
            swf::ShapeRecord::StyleChange(Box::new(swf::StyleChangeData {
                move_to: None,
                fill_style_0: Some(0),
                fill_style_1: None,
                line_style: None,
                new_styles: None,
            })),
            swf::ShapeRecord::StyleChange(Box::new(swf::StyleChangeData {
                move_to: None,
                fill_style_0: None,
                fill_style_1: None,
                line_style: Some(0),
                new_styles: None,
            })),
        ];
        shape
    }

    #[test]
    fn lazy_shape_ast_round_trip_and_cold_eviction() {
        // Two independent parses of the retained tag body agree bit-for-bit.
        let parsed = decode_shape_bytes(&MINIMAL_DEFINE_SHAPE, 32, 1)
            .expect("the minimal DefineShape fixture parses");
        assert_eq!(parsed, minimal_shape());
        assert_eq!(
            decode_shape_bytes(&MINIMAL_DEFINE_SHAPE, 32, 1),
            Some(minimal_shape())
        );

        // A lazily built shape starts with no decoded AST at all.
        let slot = RefCell::new(None::<swf::Shape>);
        let last_frame = Cell::new(0u64);
        assert_eq!(slot_cpu_bytes(&slot), 0);

        // The first read fills in the decoded AST and records the frame it was used at.
        ensure_shape_ast(&slot, 7, || Some(styled_shape()));
        let read = read_shape_ast(&slot, &last_frame, 5, |shape| shape.clone());
        assert_eq!(read, styled_shape());
        assert!(slot_cpu_bytes(&slot) > 0);
        assert_eq!(last_frame.get(), 5);

        // A cold shape drops its decoded AST again.
        assert_eq!(evict_shape_ast(&slot, &last_frame, 6), 1);
        assert_eq!(slot_cpu_bytes(&slot), 0);

        // Re-reading after eviction re-parses identically and marks the shape warm again.
        ensure_shape_ast(&slot, 7, || {
            decode_shape_bytes(&MINIMAL_DEFINE_SHAPE, 32, 1)
        });
        let again = read_shape_ast(&slot, &last_frame, 9, |shape| shape.clone());
        assert_eq!(again, minimal_shape());
        assert_eq!(last_frame.get(), 9);

        // A shape used at/after the cutoff survives eviction.
        assert_eq!(evict_shape_ast(&slot, &last_frame, 9), 0);
        assert!(slot.borrow().is_some());
    }

    #[test]
    fn shape_cpu_bytes_counts_boxed_style_changes() {
        // An empty shape retains nothing.
        assert_eq!(shape_cpu_bytes_of(&minimal_shape()), 0);

        // The record buffer plus each boxed style-change payload are counted.
        let styled = shape_cpu_bytes_of(&styled_shape());
        assert!(
            styled
                >= 2 * std::mem::size_of::<swf::ShapeRecord>()
                    + 2 * std::mem::size_of::<swf::StyleChangeData>()
        );
        assert_eq!(slot_cpu_bytes(&RefCell::new(None::<swf::Shape>)), 0);
    }

    #[test]
    fn decode_shape_bytes_rejects_garbage() {
        assert!(decode_shape_bytes(&[0x00], 32, 1).is_none());
    }

    fn slot_cpu_bytes(slot: &RefCell<Option<swf::Shape>>) -> usize {
        slot.borrow().as_ref().map_or(0, shape_cpu_bytes_of)
    }
}
