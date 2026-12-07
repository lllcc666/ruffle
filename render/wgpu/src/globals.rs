//use super::utils::create_debug_label;
use bytemuck::{Pod, Zeroable};
use ruffle_render::{matrix3d::Matrix3D, perspective_projection::PerspectiveProjection};
use wgpu::util::DeviceExt;

/// A physical surface within its original logical viewport, in pixels.
#[derive(Copy, Clone, Debug, Hash, Eq, PartialEq)]
pub struct ViewRegion {
    pub full_width: u32,
    pub full_height: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl ViewRegion {
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            full_width: width,
            full_height: height,
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub fn crop(self, [x, y, width, height]: [u32; 4]) -> Self {
        debug_assert!(width > 0 && height > 0);
        debug_assert!(x + width <= self.width && y + height <= self.height);
        Self {
            x: self.x + x,
            y: self.y + y,
            width,
            height,
            ..self
        }
    }
}

#[derive(Debug)]
pub struct Globals {
    bind_group: wgpu::BindGroup,
    _buffer: wgpu::Buffer,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct GlobalsUniform {
    global_matrix: [[f32; 4]; 4],
}

fn crop_matrix(view: ViewRegion) -> Matrix3D {
    let width = view.width as f32;
    let height = view.height as f32;
    let full_width = view.full_width as f32;
    let full_height = view.full_height as f32;
    Matrix3D {
        raw_data: [
            full_width / width,
            0.0,
            0.0,
            0.0,
            0.0,
            full_height / height,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            (full_width - 2.0 * view.x as f32 - width) / width,
            (2.0 * view.y as f32 + height - full_height) / height,
            0.0,
            1.0,
        ],
    }
}

impl Globals {
    pub fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, view: ViewRegion) -> Self {
        let viewport_width = view.full_width;
        let viewport_height = view.full_height;
        // TODO: Currently, only the fixed default (Default::default) PerspectiveProjection is globally used for all objects.
        // Should support .transform.perspectiveProjection of each display object.
        // The global_matrix should be renamed/devided when supporting them.

        // film coordinates <= camera coordinates <= world coordinates <= model coordinates
        //                  ^ projection_matrix   ^ view_matrix        ^ model matrix
        //                  <==================================>
        //                             global_matrix
        //                   := projection_matrix x view_matrix

        let vw = viewport_width as f32 / 2.0;
        let vh = viewport_height as f32 / 2.0;

        // TODO: This matrix needs verification. Is it properly scaling?
        let view_matrix = Matrix3D {
            #[rustfmt::skip]
            raw_data: [
                (1.0 / vw), 0.0, 0.0, 0.0,
                0.0, (-1.0 / vh), 0.0, 0.0,
                0.0, 0.0, (1.0 / vw), 0.0,
                -1.0, 1.0, 0.0, 1.0,
            ],
        };

        let projection_matrix = {
            // TODO: Consider PerspectiveProjection.projectionCenter.

            let perspective_projection = PerspectiveProjection::default();

            let perspective_projection_matrix = perspective_projection.to_matrix3d(2.0);

            let move_origin_matrix = {
                // AS3 places Viewpoint at (0, 0, -focalLength) in its coordination system.
                // Move Viewpoint to the origin (0, 0, 0) in order to have the projection work.
                let focal_length = perspective_projection.focal_length(2.0);
                Matrix3D::translate(0.0, 0.0, focal_length)
            };

            perspective_projection_matrix.multiply(&move_origin_matrix)
        };

        let global_matrix = projection_matrix.multiply(&view_matrix);
        let global_matrix = if view == ViewRegion::full(view.full_width, view.full_height) {
            global_matrix
        } else {
            crop_matrix(view).multiply(&global_matrix)
        };

        let global_matrix: [[f32; 4]; 4] = bytemuck::cast(global_matrix.raw_data);

        let temp_label = create_debug_label!("Globals buffer");
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: temp_label.as_deref(),
            contents: bytemuck::cast_slice(&[GlobalsUniform { global_matrix }]),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let bind_group_label = create_debug_label!("Globals bind group");
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: bind_group_label.as_deref(),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });

        Self {
            bind_group,
            _buffer: buffer,
        }
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_projection_preserves_pixel_centers_and_composes() {
        let root = ViewRegion::full(3206, 2248);
        let outer = root.crop([230, 105, 800, 600]);
        let inner = outer.crop([17, 29, 210, 180]);
        let outer_matrix = crop_matrix(outer);
        let local = ViewRegion {
            full_width: outer.width,
            full_height: outer.height,
            x: 17,
            y: 29,
            width: 210,
            height: 180,
        };
        let composed = crop_matrix(local).multiply(&outer_matrix);
        let direct = crop_matrix(inner);
        for (a, b) in composed.raw_data.iter().zip(direct.raw_data) {
            assert!((a - b).abs() < 0.0001, "{a} != {b}");
        }
        let x = 250.5_f32;
        let y = 140.5_f32;
        let parent_x = 2.0 * x / root.full_width as f32 - 1.0;
        let parent_y = 1.0 - 2.0 * y / root.full_height as f32;
        let m = direct.raw_data;
        let child_x = m[0] * parent_x + m[12];
        let child_y = m[5] * parent_y + m[13];
        let actual_x = (child_x + 1.0) * inner.width as f32 / 2.0;
        let actual_y = (1.0 - child_y) * inner.height as f32 / 2.0;
        assert!((actual_x - (x - inner.x as f32)).abs() < 0.001);
        assert!((actual_y - (y - inner.y as f32)).abs() < 0.001);
    }
}
