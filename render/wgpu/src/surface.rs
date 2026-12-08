mod bounds;
pub mod buffers;
mod chunk;
mod commands;
pub mod mask;
pub mod target;

use crate::as_texture;
use crate::backend::RenderTargetMode;
use crate::blend::ComplexBlend;
use crate::buffer_pool::TexturePool;
use crate::filters::FilterSource;
use crate::globals::ViewRegion;
use crate::mesh::{DrawType, as_mesh};
use crate::pixel_bender::{ShaderMode, run_pixelbender_shader_impl};
use crate::surface::buffers::ChunkBuffers;
pub use crate::surface::commands::LayerRef;
use crate::surface::commands::chunk_blends;
use crate::utils::run_copy_pipeline;
use crate::utils::supported_sample_count;
use crate::{Descriptors, Pipelines};
use chunk::{Chunk, CommandRenderer};
use ruffle_render::commands::{Command, CommandList, RenderBlendMode};
use ruffle_render::pixel_bender_support::{ImageInputTexture, PixelBenderShaderArgument};
use ruffle_render::quality::StageQuality;
use std::sync::Arc;
use target::CommandTarget;
use tracing::instrument;
use wgpu::util::DeviceExt;
use wgpu_profiler::Scope;

use crate::surface::mask::MaskState;
use chunk::ChunkBlendMode;

#[cfg(test)]
thread_local! {
    pub(crate) static FORCE_FULL_BLENDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FORCE_UNSTREAMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FORCE_STREAMING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Deferred chunks keep all intermediate blend/mask textures alive at once. For
// independent single-sample layers, consume each completed chunk before encoding
// the next one so the bounded texture pool can safely reuse the same resources.
fn independent_layers(commands: &CommandList, target: &wgpu::Texture) -> bool {
    commands.commands.iter().all(|command| match command {
        Command::RenderBitmap { bitmap, .. } => &as_texture(bitmap).texture != target,
        Command::RenderShape { shape, .. } => !as_mesh(shape).draws.iter().any(
            |draw| matches!(&draw.draw_type, DrawType::Bitmap { texture, .. } if texture == target),
        ),
        Command::RenderStage3D { .. } | Command::Blend(_, RenderBlendMode::Shader(_)) => false,
        Command::Blend(nested, RenderBlendMode::Builtin(_)) => independent_layers(nested, target),
        Command::RenderAlphaMask {
            maskee_commands,
            mask_commands,
        } => {
            independent_layers(maskee_commands, target) && independent_layers(mask_commands, target)
        }
        Command::DrawRect { .. }
        | Command::DrawLine { .. }
        | Command::DrawLineRect { .. }
        | Command::PushMask
        | Command::ActivateMask
        | Command::DeactivateMask
        | Command::PopMask => true,
    })
}

const STREAMING_SEGMENT_TARGET_BYTES: u64 = 48 * 1024 * 1024;
const MAX_LAYERS_PER_SEGMENT: u32 = 64;

#[cfg(all(test, target_os = "windows"))]
pub(crate) fn streamable_segments(
    commands: CommandList,
    target: &wgpu::Texture,
    sample_count: u32,
) -> Vec<CommandList> {
    streamable_segments_in_view(
        commands,
        target,
        sample_count,
        ViewRegion::full(target.width(), target.height()),
    )
}

fn streamable_segments_in_view(
    commands: CommandList,
    target: &wgpu::Texture,
    sample_count: u32,
    view: ViewRegion,
) -> Vec<CommandList> {
    #[cfg(test)]
    if FORCE_UNSTREAMED.with(|disabled| disabled.get()) {
        return vec![commands];
    }
    if sample_count != 1 {
        return vec![commands];
    }
    plan_segments(commands, view, Some(target))
}

fn plan_segments(
    commands: CommandList,
    view: ViewRegion,
    target: Option<&wgpu::Texture>,
) -> Vec<CommandList> {
    use crate::surface::bounds::command_allocation_bytes;
    use crate::surface::mask::MaskMode;
    let mut mask = MaskState::empty();
    let mut costs = Vec::with_capacity(commands.commands.len());
    let mut estimated_bytes = 0u64;
    let mut layers = 0u32;
    let mut safe_boundaries = 0u32;
    for command in &commands.commands {
        let cost = command_allocation_bytes(command, mask, view);
        let layer_count = if cost > 0 {
            match command {
                Command::RenderAlphaMask { .. } => 2,
                Command::Blend(..) => 1,
                _ => 0,
            }
        } else {
            0
        };
        estimated_bytes = estimated_bytes.saturating_add(cost);
        layers = layers.saturating_add(layer_count);
        if layer_count > 0 && matches!(mask.mode, MaskMode::NoMask | MaskMode::DrawMaskedContent) {
            safe_boundaries += 1;
        }
        costs.push((cost, layer_count));
        match command {
            Command::PushMask
                if matches!(mask.mode, MaskMode::NoMask | MaskMode::DrawMaskedContent) =>
            {
                mask.push_mask()
            }
            Command::ActivateMask if mask.count > 0 && mask.mode == MaskMode::DrawMaskStencil => {
                mask.activate_mask()
            }
            Command::DeactivateMask
                if mask.count > 0 && mask.mode == MaskMode::DrawMaskedContent =>
            {
                mask.deactivate_mask()
            }
            Command::PopMask if mask.count > 0 && mask.mode == MaskMode::ClearMaskStencil => {
                mask.pop_mask()
            }
            Command::PushMask
            | Command::ActivateMask
            | Command::DeactivateMask
            | Command::PopMask => return vec![commands],
            _ => {}
        }
    }
    let budget_exceeded = estimated_bytes > crate::buffer_pool::MAX_CACHED_TEXTURE_BYTES / 2;
    #[cfg(test)]
    let forced_streaming = FORCE_STREAMING.with(|force| force.get());
    #[cfg(not(test))]
    let forced_streaming = false;
    if mask.count != 0
        || safe_boundaries < 2
        || layers < 4
        || !(budget_exceeded || forced_streaming)
        || target.is_some_and(|texture| !independent_layers(&commands, texture))
    {
        return vec![commands];
    }
    let max_layers = if forced_streaming && !budget_exceeded {
        1
    } else {
        MAX_LAYERS_PER_SEGMENT
    };
    let mut segments = Vec::new();
    let mut current = CommandList::new();
    let mut split_mask = MaskState::empty();
    let mut segment_bytes = 0u64;
    let mut segment_layers = 0u32;
    for (command, (cost, layer_count)) in commands.commands.into_iter().zip(costs) {
        let can_split = matches!(
            split_mask.mode,
            MaskMode::NoMask | MaskMode::DrawMaskedContent
        );
        if can_split
            && cost > 0
            && segment_layers > 0
            && (segment_bytes.saturating_add(cost) > STREAMING_SEGMENT_TARGET_BYTES
                || segment_layers.saturating_add(layer_count) > max_layers)
        {
            segments.push(std::mem::take(&mut current));
            segment_bytes = 0;
            segment_layers = 0;
        }
        match command {
            Command::PushMask => split_mask.push_mask(),
            Command::ActivateMask => split_mask.activate_mask(),
            Command::DeactivateMask => split_mask.deactivate_mask(),
            Command::PopMask => split_mask.pop_mask(),
            _ => {}
        }
        current.commands.push(command);
        segment_bytes = segment_bytes.saturating_add(cost);
        segment_layers = segment_layers.saturating_add(layer_count);
        let can_split_after = matches!(
            split_mask.mode,
            MaskMode::NoMask | MaskMode::DrawMaskedContent
        );
        if can_split_after
            && cost > 0
            && (segment_bytes >= STREAMING_SEGMENT_TARGET_BYTES || segment_layers >= max_layers)
        {
            segments.push(std::mem::take(&mut current));
            segment_bytes = 0;
            segment_layers = 0;
        }
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

#[derive(Debug)]
pub struct Surface {
    size: wgpu::Extent3d,
    view: ViewRegion,
    quality: StageQuality,
    sample_count: u32,
    pipelines: Arc<Pipelines>,
    format: wgpu::TextureFormat,
}

impl Surface {
    pub fn new(
        descriptors: &Descriptors,
        quality: StageQuality,
        width: u32,
        height: u32,
        frame_buffer_format: wgpu::TextureFormat,
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let sample_count = supported_sample_count(
            &descriptors.adapter,
            quality.sample_count(),
            frame_buffer_format,
        );
        let pipelines = descriptors.pipelines(sample_count, frame_buffer_format);
        Self {
            size,
            view: ViewRegion::full(width, height),
            quality,
            sample_count,
            pipelines,
            format: frame_buffer_format,
        }
    }

    pub(crate) fn with_view(
        descriptors: &Descriptors,
        quality: StageQuality,
        view: ViewRegion,
        format: wgpu::TextureFormat,
    ) -> Self {
        let mut surface = Self::new(descriptors, quality, view.width, view.height, format);
        surface.view = view;
        surface
    }

    #[expect(clippy::too_many_arguments)]
    #[instrument(level = "debug", skip_all)]
    pub fn draw_commands_and_copy_to<'encoder, 'global: 'encoder>(
        &self,
        frame_view: &wgpu::TextureView,
        render_target_mode: RenderTargetMode,
        descriptors: &'global Descriptors,
        staging_belt: &'global mut wgpu::util::StagingBelt,
        chunk_buffers: &'global mut ChunkBuffers,
        draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
        commands: CommandList,
        layer: LayerRef<'encoder>,
        texture_pool: &'global mut TexturePool,
    ) {
        let target = self.draw_commands(
            render_target_mode,
            descriptors,
            commands,
            staging_belt,
            chunk_buffers,
            draw_encoder,
            layer,
            texture_pool,
        );

        run_copy_pipeline(
            descriptors,
            self.format,
            frame_view,
            target.color_view(),
            1,
            draw_encoder,
        );
    }

    #[expect(clippy::too_many_arguments)]
    #[instrument(level = "debug", skip_all)]
    pub fn draw_commands<'encoder, 'global: 'encoder>(
        &self,
        render_target_mode: RenderTargetMode,
        descriptors: &'encoder Descriptors,
        commands: CommandList,
        staging_belt: &'encoder mut wgpu::util::StagingBelt,
        chunk_buffers: &'encoder mut ChunkBuffers,
        draw_encoder: &'encoder mut Scope<'global, wgpu::CommandEncoder>,
        nearest_layer: LayerRef<'encoder>,
        texture_pool: &'encoder mut TexturePool,
    ) -> CommandTarget {
        // Stream all single-sample targets (offscreen draws, bitmap caches, and
        // nested blends) whenever concurrent intermediate layers exceed the pool budget.
        let allow_streaming = true;
        let target = CommandTarget::new_with_view(
            descriptors,
            texture_pool,
            self.size,
            self.view,
            self.format,
            self.sample_count,
            render_target_mode,
            draw_encoder,
        );

        let mut mask_state = MaskState::empty();
        let segments = if allow_streaming {
            streamable_segments_in_view(
                commands,
                target.color_texture(),
                self.sample_count,
                self.view,
            )
        } else {
            vec![commands]
        };
        if segments.len() > 1 {
            texture_pool.note_streamed_surface(segments.len());
        }
        for segment in segments {
            let chunks = chunk_blends(
                segment,
                descriptors,
                staging_belt,
                chunk_buffers,
                draw_encoder,
                self.quality,
                target.width(),
                target.height(),
                self.view,
                match nearest_layer {
                    LayerRef::Current => LayerRef::Parent(&target),
                    layer => layer,
                },
                texture_pool,
                mask_state,
            );

            for chunk in chunks {
                match chunk {
                    Chunk::Draw {
                        chunk,
                        needs_stencil,
                        chunk_buffer_builder,
                    } => {
                        chunk_buffer_builder.copy_to(
                            staging_belt,
                            &descriptors.device,
                            draw_encoder,
                            chunk_buffers,
                        );
                        let mut render_pass = draw_encoder.scoped_render_pass(
                            format!(
                                "Chunked draw calls {}",
                                if needs_stencil {
                                    "(with stencil)"
                                } else {
                                    "(Stencilless)"
                                }
                            ),
                            wgpu::RenderPassDescriptor {
                                color_attachments: &[target.color_attachments()],
                                depth_stencil_attachment: if needs_stencil {
                                    target.stencil_attachment(descriptors, texture_pool)
                                } else {
                                    None
                                },
                                ..Default::default()
                            },
                        );
                        render_pass.set_bind_group(0, target.globals().bind_group(), &[]);
                        render_pass.set_bind_group(1, &chunk_buffers.bind_group, &[]);
                        let mut renderer = CommandRenderer::new(
                            &self.pipelines,
                            chunk_buffers,
                            &mut mask_state,
                            needs_stencil,
                        );

                        for command in &chunk {
                            renderer.execute(&mut render_pass.scope(command.name()), command);
                        }
                    }
                    Chunk::Blend {
                        texture,
                        blend_mode: ChunkBlendMode::Shader(shader),
                        needs_stencil,
                        ..
                    } => {
                        assert!(!needs_stencil, "Shader blend mode not implemented in masks");
                        let parent_blend_buffer =
                            target.update_blend_buffer(descriptors, texture_pool, draw_encoder);
                        run_pixelbender_shader_impl(
                            descriptors,
                            shader,
                            ShaderMode::Filter,
                            &[
                                PixelBenderShaderArgument::ImageInput {
                                    index: 0,
                                    channels: 0xFF,
                                    name: "background".to_string(),
                                    texture: Some(ImageInputTexture::TextureRef(
                                        parent_blend_buffer.texture(),
                                    )),
                                },
                                PixelBenderShaderArgument::ImageInput {
                                    index: 1,
                                    channels: 0xff,
                                    name: "foreground".to_string(),
                                    texture: Some(ImageInputTexture::TextureRef(texture.texture())),
                                },
                            ],
                            parent_blend_buffer.texture(),
                            draw_encoder,
                            staging_belt,
                            target.color_attachments(),
                            target.sample_count(),
                            &FilterSource::for_entire_texture(texture.texture()),
                        )
                        .expect("Failed to run PixelBender blend mode");
                    }
                    Chunk::Blend {
                        texture,
                        blend_mode: ChunkBlendMode::Complex(blend_mode),
                        needs_stencil,
                        rect,
                    } => {
                        let parent = match blend_mode {
                            ComplexBlend::Alpha | ComplexBlend::Erase => {
                                match nearest_layer {
                                    LayerRef::None => {
                                        // An Alpha or Erase with no Layer above it should be ignored
                                        continue;
                                    }
                                    LayerRef::Current => &target,
                                    LayerRef::Parent(layer) => layer,
                                }
                            }
                            _ => &target,
                        };

                        let parent_blend_buffer =
                            parent.copy_blend_region(descriptors, texture_pool, draw_encoder, rect);
                        let rect_uniform = [
                            rect[0] as f32 / target.width() as f32,
                            rect[1] as f32 / target.height() as f32,
                            rect[2] as f32 / target.width() as f32,
                            rect[3] as f32 / target.height() as f32,
                        ];
                        let rect_buffer = descriptors.device.create_buffer_init(
                            &wgpu::util::BufferInitDescriptor {
                                label: Some("Complex blend region"),
                                contents: bytemuck::cast_slice(&rect_uniform),
                                usage: wgpu::BufferUsages::UNIFORM,
                            },
                        );

                        let blend_bind_group =
                            descriptors
                                .device
                                .create_bind_group(&wgpu::BindGroupDescriptor {
                                    label: create_debug_label!(
                                        "Complex blend binds {:?} {}",
                                        blend_mode,
                                        if needs_stencil {
                                            "(with stencil)"
                                        } else {
                                            "(Stencilless)"
                                        }
                                    )
                                    .as_deref(),
                                    layout: &descriptors.bind_layouts.blend,
                                    entries: &[
                                        wgpu::BindGroupEntry {
                                            binding: 0,
                                            resource: wgpu::BindingResource::TextureView(
                                                parent_blend_buffer.view(),
                                            ),
                                        },
                                        wgpu::BindGroupEntry {
                                            binding: 1,
                                            resource: wgpu::BindingResource::TextureView(
                                                texture.view(),
                                            ),
                                        },
                                        wgpu::BindGroupEntry {
                                            binding: 2,
                                            resource: wgpu::BindingResource::Sampler(
                                                descriptors
                                                    .bitmap_samplers
                                                    .get_sampler(false, false),
                                            ),
                                        },
                                        wgpu::BindGroupEntry {
                                            binding: 3,
                                            resource: rect_buffer.as_entire_binding(),
                                        },
                                    ],
                                });

                        let mut render_pass =
                            draw_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: create_debug_label!(
                                    "Complex blend {:?} {}",
                                    blend_mode,
                                    if needs_stencil {
                                        "(with stencil)"
                                    } else {
                                        "(Stencilless)"
                                    }
                                )
                                .as_deref(),
                                color_attachments: &[target.color_attachments()],
                                depth_stencil_attachment: if needs_stencil {
                                    target.stencil_attachment(descriptors, texture_pool)
                                } else {
                                    None
                                },
                                ..Default::default()
                            });
                        render_pass.set_bind_group(0, target.globals().bind_group(), &[]);

                        if needs_stencil {
                            mask_state.apply_stencil_reference(&mut render_pass);
                            render_pass.set_pipeline(
                                self.pipelines.complex_blends[blend_mode]
                                    .pipeline_for(mask_state.mode),
                            );
                        } else {
                            render_pass.set_pipeline(
                                self.pipelines.complex_blends[blend_mode].stencilless_pipeline(),
                            );
                        }

                        render_pass.set_bind_group(2, &blend_bind_group, &[]);

                        render_pass.set_vertex_buffer(
                            0,
                            descriptors
                                .quad
                                .vertex_buffer
                                .slice(descriptors.quad.vertices_pos.clone()),
                        );
                        render_pass.set_index_buffer(
                            descriptors.quad.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );

                        render_pass.draw_indexed(descriptors.quad.indices_quad.clone(), 0, 0..1);
                    }
                }
            }
        }

        // If nothing happened, ensure it's cleared so we don't operate on garbage data
        target.ensure_cleared(draw_encoder);

        target
    }

    pub fn quality(&self) -> StageQuality {
        self.quality
    }

    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub fn size(&self) -> wgpu::Extent3d {
        self.size
    }
}
