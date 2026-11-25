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

const MIN_PPEM: u8 = 8;
const MAX_PPEM: u8 = 18;
const MAX_SHAPES_PER_FACE: usize = 1024;

type GlyphKey = (u16, u8);

#[derive(Default)]
struct HintCache {
    instances: HashMap<u8, Option<HintingInstance>>,
    shapes: HashMap<GlyphKey, Option<ShapeHandle>>,
    order: VecDeque<GlyphKey>,
}

/// Only the displayed outline is hinted. Layout, selection, and hit testing
/// continue to use the original glyph and its original advance.
pub(super) struct DeviceFontHints {
    data: FontFileData,
    font_index: u32,
    units_per_em: f32,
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
    pub(super) fn new(data: FontFileData, font_index: u32, units_per_em: f32) -> Self {
        Self {
            data,
            font_index,
            units_per_em,
            cache: RefCell::default(),
        }
    }

    pub(super) fn shape(
        &self,
        glyph_id: u16,
        matrix: Matrix,
        renderer: &mut dyn RenderBackend,
    ) -> Option<ShapeHandle> {
        // The stack already includes stage/viewport scaling. Start with small,
        // nearly integer, upright pixel sizes to avoid distorting other text.
        let actual_ppem = matrix.d * self.units_per_em / Twips::TWIPS_PER_PIXEL as f32;
        let nearest = actual_ppem.round();
        if !(f32::from(MIN_PPEM)..=f32::from(MAX_PPEM)).contains(&nearest)
            || (actual_ppem - nearest).abs() > 0.025
            || !((matrix.a - matrix.d).abs() <= matrix.d * 0.002)
            || matrix.b.abs() > matrix.d * 0.002
            || matrix.c.abs() > matrix.d * 0.002
        {
            return None;
        }
        let ppem = nearest as u8;
        let key = (glyph_id, ppem);
        let mut cache = self.cache.borrow_mut();
        if let Some(handle) = cache.shapes.get(&key) {
            return handle.clone();
        }

        let handle = self
            .draw(glyph_id, ppem, &mut cache)
            .and_then(|drawing| drawing.register_or_replace(renderer));
        if cache.shapes.len() >= MAX_SHAPES_PER_FACE
            && let Some(old_key) = cache.order.pop_front()
        {
            cache.shapes.remove(&old_key);
        }
        cache.order.push_back(key);
        cache.shapes.insert(key, handle.clone());
        handle
    }

    fn draw(&self, glyph_id: u16, ppem: u8, cache: &mut HintCache) -> Option<Drawing> {
        let font = FontRef::from_index(&self.data, self.font_index).ok()?;
        let outlines = OutlineGlyphCollection::with_format(&font, OutlineGlyphFormat::Glyf)?;
        let glyph = outlines.get(GlyphId::new(u32::from(glyph_id)))?;
        let instance = cache.instances.entry(ppem).or_insert_with(|| {
            HintingInstance::new(
                &outlines,
                Size::new(f32::from(ppem)),
                LocationRef::default(),
                Engine::Interpreter,
            )
            .ok()
            .filter(HintingInstance::is_enabled)
        });
        let mut pen = HintPen {
            drawing: Drawing::new(),
            units_per_pixel: self.units_per_em / f32::from(ppem),
        };
        pen.drawing.new_fill(
            Some(FillStyle::Color(Color::WHITE)),
            Some(FillRule::NonZero),
        );
        glyph
            .draw(DrawSettings::hinted(instance.as_ref()?, true), &mut pen)
            .ok()?;
        Some(pen.drawing)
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
