//! Render-only use of exact Windows SimSun monochrome EBDT strikes.
use super::FontFileData;
use crate::context::RenderContext;
use crate::drawing::Drawing;
use ruffle_render::backend::{RenderBackend, ShapeHandle};
use ruffle_render::commands::CommandHandler;
use ruffle_render::matrix::Matrix;
use ruffle_render::shape_utils::{DrawCommand, FillRule};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use swf::{Color, FillStyle, Point, Twips};
use ttf_parser::{Face, GlyphId, RasterImageFormat, Tag};

const MIN_PPEM: u16 = 12;
const MAX_PPEM: u16 = 17;
const SIZE_COUNT: usize = (MAX_PPEM - MIN_PPEM + 1) as usize;
const CACHE_LIMIT: usize = 1024;

type Key = (u16, u16); // glyph ID, ppem

#[derive(Default, Debug)]
struct Cache {
    shapes: HashMap<Key, Option<ShapeHandle>>,
    order: VecDeque<Key>,
}

#[derive(Debug)]
pub(super) struct SimSunStrikes {
    data: FontFileData,
    font_index: u32,
    units_per_em: f32,
    sizes: [bool; SIZE_COUNT],
    cache: RefCell<Cache>,
}

fn size_index(ppem: u16) -> Option<usize> {
    (MIN_PPEM..=MAX_PPEM)
        .contains(&ppem)
        .then(|| usize::from(ppem - MIN_PPEM))
}

fn strike_ppem(m: Matrix, units_per_em: f32, sizes: &[bool; SIZE_COUNT]) -> Option<u16> {
    if m.b != 0.0 || m.c != 0.0 || m.a <= 0.0 || m.d <= 0.0 {
        return None;
    }
    let factor = units_per_em / Twips::TWIPS_PER_PIXEL as f32;
    let x = m.a * factor;
    let y = m.d * factor;
    let rounded = y.round();
    if !((x - rounded).abs() <= 0.06 && (y - rounded).abs() <= 0.06) {
        return None;
    }
    let ppem = rounded as u16;
    size_index(ppem).filter(|&i| sizes[i]).map(|_| ppem)
}

impl SimSunStrikes {
    pub(super) fn new(data: FontFileData, font_index: u32, units_per_em: f32) -> Option<Self> {
        let face = Face::parse(&data, font_index).ok()?;
        face.tables().glyf.as_ref()?;
        face.tables().ebdt.as_ref()?;
        let eblc = face.raw_face().table(Tag::from_bytes(b"EBLC"))?;
        if eblc.get(..4)? != &[0, 2, 0, 0] {
            return None;
        }
        let count = u32::from_be_bytes(eblc.get(4..8)?.try_into().ok()?) as usize;
        let rows = eblc.get(8..)?.chunks_exact(48);
        if count > rows.len() {
            return None;
        }
        // ttf-parser's strike search skips ppemY and the direction flags.
        // Use only unique square horizontal monochrome sizes.
        let mut sizes = [None; SIZE_COUNT];
        for row in rows.take(count) {
            if let Some(i) = size_index(row[44].into()) {
                sizes[i] = Some(sizes[i].is_none() && row[44] == row[45] && row[46] == 1 && row[47] == 1);
            }
        }
        let sizes = sizes.map(|size| size.unwrap_or(false));
        if !sizes.iter().any(|&size| size) {
            return None;
        }
        Some(Self { data, font_index, units_per_em, sizes, cache: RefCell::default() })
    }

    pub(super) fn render(&self, glyph: u16, context: &mut RenderContext<'_, '_>) -> bool {
        let mut transform = context.transform_stack.transform();
        let m = transform.matrix;
        if transform.perspective_projection.is_some() || transform.tz != 0.0 {
            return false;
        }
        let Some(ppem) = strike_ppem(m, self.units_per_em, &self.sizes) else {
            return false;
        };
        let Some(shape) = self.shape(glyph, ppem, context.renderer) else {
            return false;
        };
        // Geometry is in the current target's pixels, including bitmap caches.
        // Snap before filtering; the cache and its integer filter offset move together.
        transform.matrix = Matrix::translate(
            m.tx.round_to_pixel_ties_even(),
            m.ty.round_to_pixel_ties_even(),
        );
        context.commands.render_shape(shape, transform);
        true
    }

    fn shape(&self, glyph: u16, ppem: u16, renderer: &mut dyn RenderBackend) -> Option<ShapeHandle> {
        let key = (glyph, ppem);
        if let Some(shape) = self.cache.borrow().shapes.get(&key) {
            return shape.clone();
        }
        // A missing strike is stable; failure to register a shape is not.
        let shape = match self.draw(glyph, ppem) {
            Some(drawing) => Some(drawing.register_or_replace(renderer)?),
            None => None,
        };
        let mut cache = self.cache.borrow_mut();
        if cache.shapes.len() == CACHE_LIMIT && let Some(key) = cache.order.pop_front() {
            cache.shapes.remove(&key);
        }
        cache.order.push_back(key);
        cache.shapes.insert(key, shape.clone());
        shape
    }

    fn draw(&self, glyph: u16, ppem: u16) -> Option<Drawing> {
        let face = Face::parse(&self.data, self.font_index).ok()?;
        let image = face.tables().ebdt?.get(GlyphId(glyph), ppem)?;
        if image.pixels_per_em != ppem
            || !(1..=32).contains(&image.width)
            || !(1..=32).contains(&image.height)
        {
            return None;
        }
        let width = usize::from(image.width);
        let height = usize::from(image.height);
        let stride = match image.format {
            RasterImageFormat::BitmapMono => width.div_ceil(8) * 8,
            RasterImageFormat::BitmapMonoPacked => width,
            _ => return None,
        };
        if image.data.len() < (stride * height).div_ceil(8) {
            return None;
        }
        let pixel = |x: usize, y: usize| {
            let bit = y * stride + x;
            image.data[bit / 8] & (0x80_u8 >> (bit % 8)) != 0
        };
        let left = i32::from(image.x);
        // ttf-parser reports the lower bearing, in y-up pixels.
        let top = -(i32::from(image.y) + i32::from(image.height));
        let point = |x, y| Point::new(Twips::from_pixels_i32(x), Twips::from_pixels_i32(y));
        let mut drawing = Drawing::new();
        drawing.new_fill(Some(FillStyle::Color(Color::WHITE)), Some(FillRule::NonZero));
        let mut has_ink = false;
        for row in 0..height {
            let mut x = 0;
            while x < width {
                if !pixel(x, row) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < width && pixel(x, row) {
                    x += 1;
                }
                let x0 = left + start as i32;
                let x1 = left + x as i32;
                let y = top + row as i32;
                drawing.draw_command(DrawCommand::MoveTo(point(x0, y)));
                for (x, y) in [(x1, y), (x1, y + 1), (x0, y + 1), (x0, y)] {
                    drawing.draw_command(DrawCommand::LineTo(point(x, y)));
                }
                has_ink = true;
            }
        }
        has_ink.then_some(drawing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_integer_axis_aligned_strikes_work_in_offscreen_coordinates() {
        let sizes = [true; SIZE_COUNT];
        let matrix = |x, y| Matrix { a: x, d: y, ..Default::default() };
        // With 20 units per em, matrix scales equal physical pixel sizes.
        for size in [11.999_f32, 12.001, 15.002, 16.059] {
            let m = matrix(size, size);
            assert_eq!(strike_ppem(m, 20.0, &sizes), Some(size.round() as u16));
        }
        assert_eq!(strike_ppem(matrix(12.061, 12.061), 20.0, &sizes), None);
        let mut offscreen = matrix(12.001, 11.999);
        offscreen.tx = Twips::from_pixels(3.2);
        offscreen.ty = Twips::from_pixels(8.7);
        assert_eq!(strike_ppem(offscreen, 20.0, &sizes), Some(12));
        assert_eq!(offscreen.tx.round_to_pixel_ties_even(), Twips::from_pixels_i32(3));
        assert_eq!(offscreen.ty.round_to_pixel_ties_even(), Twips::from_pixels_i32(9));
        let filter_offset = Twips::from_pixels_i32(-2);
        assert_eq!(
            (offscreen.ty - filter_offset).round_to_pixel_ties_even() + filter_offset,
            offscreen.ty.round_to_pixel_ties_even(),
        );
        offscreen.b = 0.1;
        assert_eq!(strike_ppem(offscreen, 20.0, &sizes), None);
        assert_eq!(strike_ppem(matrix(-12.0, 12.0), 20.0, &sizes), None);
        assert_eq!(strike_ppem(matrix(12.0, 12.0), 20.0, &[false; SIZE_COUNT]), None);
    }
}
