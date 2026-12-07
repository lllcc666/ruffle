use crate::globals::ViewRegion;
use crate::mesh::as_mesh;
use crate::surface::mask::{MaskMode, MaskState};
use ruffle_render::commands::{Command, CommandList, RenderBlendMode};
use ruffle_render::matrix::Matrix;
use ruffle_render::transform::Transform;
use swf::BlendMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenBounds {
    Bounded([u32; 4]),
    Empty,
    Unbounded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlendAllocation {
    Bounded([u32; 4]),
    Empty,
    Full,
}

pub(crate) fn safe_blend(mode: &RenderBlendMode) -> bool {
    matches!(
        mode,
        RenderBlendMode::Builtin(
            BlendMode::Normal
                | BlendMode::Layer
                | BlendMode::Add
                | BlendMode::Screen
                | BlendMode::Subtract
                | BlendMode::Multiply
                | BlendMode::Lighten
                | BlendMode::Darken
                | BlendMode::Difference
                | BlendMode::Invert
                | BlendMode::Overlay
                | BlendMode::HardLight
        )
    )
}

fn is_2d(transform: &Transform) -> bool {
    transform.tz == 0.0 && transform.perspective_projection.is_none()
}

fn union(a: ScreenBounds, b: ScreenBounds) -> ScreenBounds {
    match (a, b) {
        (ScreenBounds::Unbounded, _) | (_, ScreenBounds::Unbounded) => ScreenBounds::Unbounded,
        (ScreenBounds::Empty, b) => b,
        (a, ScreenBounds::Empty) => a,
        (ScreenBounds::Bounded([ax, ay, aw, ah]), ScreenBounds::Bounded([bx, by, bw, bh])) => {
            let x = ax.min(bx);
            let y = ay.min(by);
            let right = (ax + aw).max(bx + bw);
            let bottom = (ay + ah).max(by + bh);
            ScreenBounds::Bounded([x, y, right - x, bottom - y])
        }
    }
}

fn transformed_bounds(matrix: Matrix, bounds: [f32; 4], view: ViewRegion) -> ScreenBounds {
    let tx = matrix.tx.to_pixels() as f32;
    let ty = matrix.ty.to_pixels() as f32;
    let values = [
        matrix.a, matrix.b, matrix.c, matrix.d, tx, ty, bounds[0], bounds[1], bounds[2], bounds[3],
    ];
    // Large coordinates can lose more than a pixel to f32 cancellation on the GPU.
    if values.iter().any(|v| !v.is_finite() || v.abs() > 262_144.0) {
        return ScreenBounds::Unbounded;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for x in [bounds[0], bounds[2]] {
        for y in [bounds[1], bounds[3]] {
            let terms = [matrix.a * x, matrix.c * y, matrix.b * x, matrix.d * y];
            if terms.iter().any(|v| !v.is_finite() || v.abs() > 262_144.0) {
                return ScreenBounds::Unbounded;
            }
            let px = terms[0] + terms[1] + tx;
            let py = terms[2] + terms[3] + ty;
            if !px.is_finite() || !py.is_finite() || px.abs() > 262_144.0 || py.abs() > 262_144.0 {
                return ScreenBounds::Unbounded;
            }
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }
    // Two pixels also cover DX12's emulated line thickness and half-pixel offset.
    let left = (min_x - 2.0).floor().max(view.x as f32);
    let top = (min_y - 2.0).floor().max(view.y as f32);
    let right = (max_x + 2.0).ceil().min((view.x + view.width) as f32);
    let bottom = (max_y + 2.0).ceil().min((view.y + view.height) as f32);
    if right <= left || bottom <= top {
        return ScreenBounds::Empty;
    }
    let x = left as u32 - view.x;
    let y = top as u32 - view.y;
    ScreenBounds::Bounded([x, y, right as u32 - view.x - x, bottom as u32 - view.y - y])
}

pub(crate) fn estimate_command_list_screen_bounds(
    commands: &CommandList,
    view: ViewRegion,
) -> ScreenBounds {
    let mut result = ScreenBounds::Empty;
    let mut mask = MaskState::empty();
    for command in &commands.commands {
        let next = match command {
            Command::RenderBitmap {
                transform,
                pixel_snapping,
                region,
                ..
            } => {
                if !is_2d(transform) {
                    return ScreenBounds::Unbounded;
                }
                let mut matrix = transform.matrix;
                if [matrix.a, matrix.b, matrix.c, matrix.d]
                    .iter()
                    .any(|value| !value.is_finite())
                {
                    return ScreenBounds::Unbounded;
                }
                pixel_snapping.apply(&mut matrix);
                matrix *= Matrix::scale(region.width() as f32, region.height() as f32);
                transformed_bounds(matrix, [0.0, 0.0, 1.0, 1.0], view)
            }
            Command::RenderShape { shape, transform } => {
                if !is_2d(transform) {
                    return ScreenBounds::Unbounded;
                }
                let mesh = as_mesh(shape);
                match mesh.bounds {
                    Some(bounds) => transformed_bounds(transform.matrix, bounds, view),
                    None if mesh.draws.is_empty() => ScreenBounds::Empty,
                    None => ScreenBounds::Unbounded,
                }
            }
            Command::DrawRect { matrix, .. }
            | Command::DrawLine { matrix, .. }
            | Command::DrawLineRect { matrix, .. } => {
                transformed_bounds(*matrix, [0.0, 0.0, 1.0, 1.0], view)
            }
            Command::Blend(nested, mode) if safe_blend(mode) => {
                // The full-screen quad can modify stencil outside the visible source.
                if matches!(
                    mask.mode,
                    MaskMode::DrawMaskStencil | MaskMode::ClearMaskStencil
                ) {
                    return ScreenBounds::Unbounded;
                }
                estimate_command_list_screen_bounds(nested, view)
            }
            Command::PushMask
                if matches!(mask.mode, MaskMode::NoMask | MaskMode::DrawMaskedContent) =>
            {
                // Keep nested stencil masks full-sized until pixel parity is verified.
                if mask.count != 0 {
                    return ScreenBounds::Unbounded;
                }
                mask.push_mask();
                ScreenBounds::Empty
            }
            Command::ActivateMask if mask.count > 0 && mask.mode == MaskMode::DrawMaskStencil => {
                mask.activate_mask();
                ScreenBounds::Empty
            }
            Command::DeactivateMask
                if mask.count > 0 && mask.mode == MaskMode::DrawMaskedContent =>
            {
                mask.deactivate_mask();
                ScreenBounds::Empty
            }
            Command::PopMask if mask.count > 0 && mask.mode == MaskMode::ClearMaskStencil => {
                mask.pop_mask();
                ScreenBounds::Empty
            }
            _ => ScreenBounds::Unbounded,
        };
        result = union(result, next);
        if result == ScreenBounds::Unbounded {
            return result;
        }
    }
    if mask.count != 0 {
        ScreenBounds::Unbounded
    } else {
        result
    }
}

pub(crate) fn blend_allocation(
    commands: &CommandList,
    mode: &RenderBlendMode,
    mask: MaskState,
    view: ViewRegion,
) -> BlendAllocation {
    #[cfg(test)]
    if super::FORCE_FULL_BLENDS.with(|flag| flag.get()) {
        return BlendAllocation::Full;
    }
    if !safe_blend(mode)
        || matches!(
            mask.mode,
            MaskMode::DrawMaskStencil | MaskMode::ClearMaskStencil
        )
    {
        return BlendAllocation::Full;
    }
    match estimate_command_list_screen_bounds(commands, view) {
        ScreenBounds::Empty => BlendAllocation::Empty,
        ScreenBounds::Bounded(rect) => {
            let area = u64::from(rect[2]) * u64::from(rect[3]);
            let full_area = u64::from(view.width) * u64::from(view.height);
            // Avoid new projections and scratch buffers when the saving is negligible.
            if area < full_area && full_area - area > full_area / 20 {
                BlendAllocation::Bounded(rect)
            } else {
                BlendAllocation::Full
            }
        }
        _ => BlendAllocation::Full,
    }
}

/// Conservative bytes held for the immediate layer and nested intermediates.
pub(crate) fn command_allocation_bytes(
    command: &Command,
    mask: MaskState,
    view: ViewRegion,
) -> u64 {
    let full = u64::from(view.width)
        .saturating_mul(u64::from(view.height))
        .saturating_mul(4);
    match command {
        Command::RenderAlphaMask { .. } => full.saturating_mul(2),
        Command::Blend(nested, mode) => {
            let (bytes, nested_view) = match blend_allocation(nested, mode, mask, view) {
                BlendAllocation::Empty => return 0,
                BlendAllocation::Bounded(rect) => {
                    (u64::from(rect[2]) * u64::from(rect[3]) * 4, view.crop(rect))
                }
                BlendAllocation::Full => (full, view),
            };
            let scratch = match mode {
                RenderBlendMode::Builtin(
                    BlendMode::Normal
                    | BlendMode::Layer
                    | BlendMode::Add
                    | BlendMode::Screen
                    | BlendMode::Subtract,
                ) => 0,
                _ => bytes,
            };
            let mut nested_mask = MaskState::empty();
            let mut nested_bytes = 0u64;
            for child in &nested.commands {
                nested_bytes = nested_bytes.saturating_add(command_allocation_bytes(
                    child,
                    nested_mask,
                    nested_view,
                ));
                match child {
                    Command::PushMask
                        if matches!(
                            nested_mask.mode,
                            MaskMode::NoMask | MaskMode::DrawMaskedContent
                        ) =>
                    {
                        nested_mask.push_mask()
                    }
                    Command::ActivateMask
                        if nested_mask.mode == MaskMode::DrawMaskStencil
                            && nested_mask.count > 0 =>
                    {
                        nested_mask.activate_mask()
                    }
                    Command::DeactivateMask
                        if nested_mask.mode == MaskMode::DrawMaskedContent
                            && nested_mask.count > 0 =>
                    {
                        nested_mask.deactivate_mask()
                    }
                    Command::PopMask
                        if nested_mask.mode == MaskMode::ClearMaskStencil
                            && nested_mask.count > 0 =>
                    {
                        nested_mask.pop_mask()
                    }
                    _ => {}
                }
            }
            bytes.saturating_add(scratch).saturating_add(nested_bytes)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_render::commands::CommandHandler;
    use swf::{Color, Twips};

    fn rect(x: i32, y: i32, w: f32, h: f32) -> Matrix {
        Matrix::create_box(w, h, Twips::from_pixels_i32(x), Twips::from_pixels_i32(y))
    }
    fn rectangle(matrix: Matrix) -> CommandList {
        let mut commands = CommandList::new();
        commands.draw_rect(Color::WHITE, matrix);
        commands
    }
    #[test]
    fn small_layers_use_byte_budget() {
        let view = ViewRegion::full(3206, 2248);
        let mut all = CommandList::new();
        for _ in 0..290 {
            let layer = rectangle(rect(5, 5, 300.0, 300.0));
            all.blend(layer, RenderBlendMode::Builtin(BlendMode::Normal));
        }
        let each = command_allocation_bytes(&all.commands[0], MaskState::empty(), view);
        assert_eq!(each, 304 * 304 * 4);
        assert!(each * 290 > crate::buffer_pool::MAX_CACHED_TEXTURE_BYTES / 2);
        assert!(each * 290 < u64::from(view.width) * u64::from(view.height) * 4 * 290);
        let segments = super::super::plan_segments(all, view, None);
        assert!(
            (2..=6).contains(&segments.len()),
            "{} segments for small layers",
            segments.len()
        );
    }

    #[test]
    fn nested_bounds_and_unsafe_cases_fall_back() {
        let root = ViewRegion::full(100, 80);
        let view = root.crop([10, 10, 50, 40]);
        let nested = rectangle(rect(20, 20, 12.0, 6.0));
        let mut all = CommandList::new();
        all.blend(
            nested.clone(),
            RenderBlendMode::Builtin(BlendMode::Multiply),
        );
        assert_eq!(
            estimate_command_list_screen_bounds(&all, view),
            ScreenBounds::Bounded([8, 8, 16, 10])
        );
        all.blend(nested.clone(), RenderBlendMode::Builtin(BlendMode::Erase));
        assert_eq!(
            estimate_command_list_screen_bounds(&all, view),
            ScreenBounds::Unbounded
        );
        let mut stencil_blend = CommandList::new();
        stencil_blend.commands.push(Command::PushMask);
        stencil_blend.commands.push(Command::Blend(
            nested.clone(),
            RenderBlendMode::Builtin(BlendMode::Normal),
        ));
        assert_eq!(
            estimate_command_list_screen_bounds(&stencil_blend, view),
            ScreenBounds::Unbounded
        );
        let mut nested_stencil = CommandList::new();
        nested_stencil.commands.push(Command::PushMask);
        nested_stencil.commands.push(Command::ActivateMask);
        nested_stencil.commands.push(Command::PushMask);
        assert_eq!(
            estimate_command_list_screen_bounds(&nested_stencil, view),
            ScreenBounds::Unbounded
        );
        let mut writing_mask = MaskState::empty();
        writing_mask.push_mask();
        assert_eq!(
            blend_allocation(
                &nested,
                &RenderBlendMode::Builtin(BlendMode::Normal),
                writing_mask,
                view
            ),
            BlendAllocation::Full
        );
        let mut invalid = CommandList::new();
        let mut matrix = rect(0, 0, 1.0, 1.0);
        matrix.a = f32::NAN;
        invalid.draw_rect(Color::WHITE, matrix);
        assert_eq!(
            estimate_command_list_screen_bounds(&invalid, view),
            ScreenBounds::Unbounded
        );
    }

    #[test]
    fn bounds_clip_and_empty() {
        let view = ViewRegion::full(100, 80);
        let list = rectangle(rect(10, 20, 12.0, 6.0));
        assert_eq!(
            estimate_command_list_screen_bounds(&list, view),
            ScreenBounds::Bounded([8, 18, 16, 10])
        );
        let outside = rectangle(rect(200, 200, 2.0, 2.0));
        assert_eq!(
            blend_allocation(
                &outside,
                &RenderBlendMode::Builtin(BlendMode::Normal),
                MaskState::empty(),
                view
            ),
            BlendAllocation::Empty
        );
        assert_eq!(
            blend_allocation(
                &outside,
                &RenderBlendMode::Builtin(BlendMode::Erase),
                MaskState::empty(),
                view
            ),
            BlendAllocation::Full
        );
    }
}
