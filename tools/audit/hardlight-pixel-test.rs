use std::sync::mpsc;
use wgpu::util::DeviceExt;

fn main() {
    futures::executor::block_on(run());
}

async fn run() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions::default())
        .await.expect("No DX12 adapter available for pixel fixture");
    println!("Adapter: {:?}", adapter.get_info());
    let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor::default())
        .await.expect("Cannot create GPU device");

    let source = std::env::args_os().nth(1).map(std::path::PathBuf::from)
        .expect("Pass the patched Ruffle source directory as the first argument");
    let common = std::fs::read_to_string(source.join("render/wgpu/shaders/common.wgsl"))
        .expect("Cannot read Ruffle common.wgsl");
    let hardlight = std::fs::read_to_string(source.join("render/wgpu/shaders/blend/hardlight.wgsl"))
        .expect("Cannot read Ruffle hardlight.wgsl");
    println!("Ruffle shader source: {}", source.display());
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("actual HardLight shader"),
        source: wgpu::ShaderSource::Wgsl(format!("{common}\n{hardlight}").into()),
    });

    const WIDTH: u32 = 4;
    let size = wgpu::Extent3d { width: WIDTH, height: 1, depth_or_array_layers: 1 };
    let texture = |label, usage| device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label), size, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
        usage, view_formats: &[],
    });
    let parent = texture("parent", wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let current = texture("source", wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let output = texture("output", wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let parent_pixels: [u8; 16] = [0,0,0,0, 32,16,48,64, 64,128,192,255, 32,40,64,128];
    let source_pixels: [u8; 16] = [64,32,16,128, 32,64,16,128, 64,192,128,255, 0,0,0,0];
    for (target, bytes) in [(&parent, &parent_pixels), (&current, &source_pixels)] {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: target, mip_level: 0,
                origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(WIDTH * 4), rows_per_image: Some(1) },
            size,
        );
    }
    let attrs = wgpu::vertex_attr_array![0 => Float32x2];
    let vertices: [f32; 12] = [0.,0., 1.,0., 0.,1., 0.,1., 1.,0., 1.,1.];
    let vertex = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("quad"), contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("HardLight pixel fixture"), layout: None,
        vertex: wgpu::VertexState {
            module: &shader, entry_point: Some("main_vertex"),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader, entry_point: Some("main_fragment"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm, blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })], compilation_options: Default::default(),
        }),
        primitive: Default::default(), depth_stencil: None,
        multisample: Default::default(), multiview_mask: None, cache: None,
    });
    let parent_view = parent.create_view(&Default::default());
    let source_view = current.create_view(&Default::default());
    let output_view = output.create_view(&Default::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let blend_rect = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("blend rectangle"),
        contents: bytemuck::cast_slice(&[0.0_f32, 0.0, 1.0, 1.0]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("source and destination"),
        layout: &pipeline.get_bind_group_layout(2),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&parent_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&source_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: blend_rect.as_entire_binding() },
        ],
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pixel readback"), size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("HardLight pixels"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &output_view, resolve_target: None, depth_slice: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 32.0 / 255.0, g: 40.0 / 255.0, b: 64.0 / 255.0, a: 128.0 / 255.0 }),
                    store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(2, &group, &[]);
        pass.set_vertex_buffer(0, vertex.slice(..));
        pass.draw(0..6, 0..1);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &output, mip_level: 0,
            origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(1) } },
        size,
    );
    let index = queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
    device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None })
        .expect("GPU poll failed");
    rx.recv().unwrap().expect("Pixel mapping failed");
    let bytes = slice.get_mapped_range().expect("Pixel buffer unavailable");
    let expected: [[u8; 4]; 4] = [
        [64,32,16,128], [48,64,42,160], [32,192,192,255], [32,40,64,128]
    ];
    for (i, wanted) in expected.iter().enumerate() {
        let actual = &bytes[i * 4..i * 4 + 4];
        println!("case {i}: actual={actual:?}, expected={wanted:?}");
        for channel in 0..4 {
            assert!(actual[channel].abs_diff(wanted[channel]) <= 1,
                "case {i} channel {channel}: actual {}, expected {}", actual[channel], wanted[channel]);
        }
    }
    drop(bytes);
    readback.unmap();
    println!("HardLight GPU pixel fixture passed");
}
