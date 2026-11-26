use crate::drawing::Drawing;
use ruffle_render::backend::{RenderBackend, ShapeHandle};
use ruffle_render::matrix::Matrix;
use ruffle_render::shape_utils::{DrawCommand, FillRule};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{
    DrawSettings, Engine, HintingInstance, OutlineGlyphCollection, OutlineGlyphFormat, OutlinePen,
};
use skrifa::{FontRef, GlyphId};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use swf::{Color, FillStyle, Point, Twips};

use super::FontFileData;

const MIN_PPEM: f32 = 8.0;
const MAX_PPEM: f32 = 18.0;
const PPEM_STEPS: u8 = 8;
const MAX_STRIKE_DISTANCE: f32 = 0.375;
const MAX_INSTANCES_PER_FACE: usize = 16;
const MAX_SHAPES_PER_FACE: usize = 1024;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum GlyphSize {
    Strike(u8),
    Outline(u8),
}

type GlyphKey = (u16, GlyphSize);

#[derive(Default)]
struct HintCache {
    instances: HashMap<u8, Option<HintingInstance>>,
    instance_order: VecDeque<u8>,
    shapes: HashMap<GlyphKey, Option<ShapeHandle>>,
    order: VecDeque<GlyphKey>,
}

/// Only the displayed shape is adapted. Layout, selection, and hit testing
/// continue to use the original glyph and its original advance.
pub(super) struct DeviceFontHints {
    data: FontFileData,
    font_index: u32,
    units_per_em: f32,
    has_bitmap_strikes: bool,
    cache: RefCell<HintCache>,
}

impl fmt::Debug for DeviceFontHints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceFontHints")
            .field("font_index", &self.font_index)
            .finish_non_exhaustive()
    }
}

impl DeviceFontHints {
    pub(super) fn new(
        data: FontFileData,
        font_index: u32,
        units_per_em: f32,
        has_bitmap_strikes: bool,
    ) -> Self {
        Self {
            data,
            font_index,
            units_per_em,
            has_bitmap_strikes,
            cache: RefCell::default(),
        }
    }

    pub(super) fn shape(
        &self,
        glyph_id: u16,
        matrix: &mut Matrix,
        renderer: &mut dyn RenderBackend,
    ) -> Option<ShapeHandle> {
        // The stack already includes stage/viewport scaling. Leave rotated or
        // stretched text alone, but preserve fractional sizes at normal zoom.
        let actual_ppem = matrix.d * self.units_per_em / Twips::TWIPS_PER_PIXEL as f32;
        if !(MIN_PPEM..=MAX_PPEM).contains(&actual_ppem)
            || (matrix.a - matrix.d).abs() > matrix.d * 0.002
            || matrix.b.abs() > matrix.d * 0.002
            || matrix.c.abs() > matrix.d * 0.002
        {
            return None;
        }
        let strike = actual_ppem.round();
        if self.has_bitmap_strikes
            && (actual_ppem - strike).abs() <= MAX_STRIKE_DISTANCE
            && let Some(handle) = self.cached_shape(
                (glyph_id, GlyphSize::Strike(strike as u8)),
                renderer,
                |_| self.draw_strike(glyph_id, strike as u16),
            )
        {
            // The strike geometry is in screen twips. Keep the glyph origin,
            // not its fractional outline scale; otherwise pixel edges blur.
            *matrix = Matrix::translate(matrix.tx, matrix.ty);
            return Some(handle);
        }
        let bucket = (actual_ppem * f32::from(PPEM_STEPS)).round() as u8;
        self.cached_shape((glyph_id, GlyphSize::Outline(bucket)), renderer, |cache| {
            self.draw(glyph_id, bucket, cache)
        })
    }

    fn cached_shape(
        &self,
        key: GlyphKey,
        renderer: &mut dyn RenderBackend,
        draw: impl FnOnce(&mut HintCache) -> Option<Drawing>,
    ) -> Option<ShapeHandle> {
        let mut cache = self.cache.borrow_mut();
        if let Some(handle) = cache.shapes.get(&key) {
            return handle.clone();
        }

        let handle = draw(&mut cache).and_then(|drawing| drawing.register_or_replace(renderer));
        if cache.shapes.len() >= MAX_SHAPES_PER_FACE
            && let Some(old_key) = cache.order.pop_front()
        {
            cache.shapes.remove(&old_key);
        }
        cache.order.push_back(key);
        cache.shapes.insert(key, handle.clone());
        handle
    }

    fn draw(&self, glyph_id: u16, bucket: u8, cache: &mut HintCache) -> Option<Drawing> {
        let ppem = f32::from(bucket) / f32::from(PPEM_STEPS);
        let font = FontRef::from_index(&self.data, self.font_index).ok()?;
        let outlines = OutlineGlyphCollection::with_format(&font, OutlineGlyphFormat::Glyf)?;
        let glyph = outlines.get(GlyphId::new(u32::from(glyph_id)))?;
        if !cache.instances.contains_key(&bucket) {
            if cache.instances.len() >= MAX_INSTANCES_PER_FACE
                && let Some(old_bucket) = cache.instance_order.pop_front()
            {
                cache.instances.remove(&old_bucket);
            }
            cache.instance_order.push_back(bucket);
        }
        let instance = cache.instances.entry(bucket).or_insert_with(|| {
            HintingInstance::new(
                &outlines,
                Size::new(ppem),
                LocationRef::default(),
                Engine::Interpreter,
            )
            .ok()
            .filter(HintingInstance::is_enabled)
        });
        let mut pen = Self::pen(self.units_per_em / ppem);
        glyph
            .draw(DrawSettings::hinted(instance.as_ref()?, true), &mut pen)
            .ok()?;
        Some(pen.drawing)
    }

    fn draw_strike(&self, glyph_id: u16, ppem: u16) -> Option<Drawing> {
        use ttf_parser::RasterImageFormat::{BitmapMono, BitmapMonoPacked};

        let face = ttf_parser::Face::parse(&self.data, self.font_index).ok()?;
        let image = face.glyph_raster_image(ttf_parser::GlyphId(glyph_id), ppem)?;
        if image.pixels_per_em != ppem
            || !(1..=32).contains(&image.width)
            || !(1..=32).contains(&image.height)
        {
            return None;
        }
        let width = usize::from(image.width);
        let height = usize::from(image.height);
        let stride = match image.format {
            BitmapMono => width.div_ceil(8) * 8,
            BitmapMonoPacked => width,
            _ => return None,
        };
        if image.data.len() < (stride * height).div_ceil(8) {
            return None;
        }
        let pixel = |x: usize, y: usize| {
            let bit = y * stride + x;
            image.data[bit / 8] & (0x80u8 >> (bit % 8)) != 0
        };
        let mut pen = Self::pen(Twips::TWIPS_PER_PIXEL as f32);
        let left = f32::from(image.x);
        // ttf-parser supplies the bottom bearing in a y-up coordinate system.
        let top = f32::from(image.y) + f32::from(image.height);
        let mut has_ink = false;
        for y in 0..height {
            let mut x = 0;
            while x < width {
                if !pixel(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < width && pixel(x, y) {
                    x += 1;
                }
                let y = top - y as f32;
                pen.move_to(left + start as f32, y);
                pen.line_to(left + x as f32, y);
                pen.line_to(left + x as f32, y - 1.0);
                pen.line_to(left + start as f32, y - 1.0);
                pen.line_to(left + start as f32, y);
                has_ink = true;
            }
        }
        has_ink.then_some(pen.drawing)
    }

    fn pen(units_per_pixel: f32) -> HintPen {
        let mut drawing = Drawing::new();
        drawing.new_fill(
            Some(FillStyle::Color(Color::WHITE)),
            Some(FillRule::NonZero),
        );
        HintPen {
            drawing,
            units_per_pixel,
        }
    }
}

struct HintPen {
    drawing: Drawing,
    units_per_pixel: f32,
}

impl HintPen {
    fn point(&self, x: f32, y: f32) -> Point<Twips> {
        Point::new(
            Twips::new((x * self.units_per_pixel).round() as i32),
            Twips::new((-y * self.units_per_pixel).round() as i32),
        )
    }
}

impl OutlinePen for HintPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.drawing.draw_command(DrawCommand::MoveTo(self.point(x, y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.drawing.draw_command(DrawCommand::LineTo(self.point(x, y)));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.drawing.draw_command(DrawCommand::QuadraticCurveTo {
            control: self.point(cx, cy),
            anchor: self.point(x, y),
        });
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.drawing.draw_command(DrawCommand::CubicCurveTo {
            control_a: self.point(cx0, cy0),
            control_b: self.point(cx1, cy1),
            anchor: self.point(x, y),
        });
    }

    fn close(&mut self) {
        self.drawing.close_path();
    }
}
