// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use alloc::{format, vec, vec::Vec};
use core::time::Duration;
use naga::ShaderStage as Stage;
use std::time::Instant;

const TRIANGLE: &str = r#"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2(-1.0,-1.0), vec2(-1.0,3.0), vec2(3.0,-1.0));
    return vec4(p[i], 0.0, 1.0);
}
@fragment fn ps() -> @location(0) vec4<f32> { return vec4(1.0,0.0,1.0,1.0); }
"#;

fn slot(shader: &Shader, binding: u32) -> u32 {
    shader
        .bindings
        .iter()
        .find(|s| s.binding.group == 0 && s.binding.binding == binding)
        .unwrap()
        .slot
}

#[test]
#[ignore = "requires native Windows D3D11 WARP"]
fn native_warp_resources_commands_shaders() {
    let start = Instant::now();
    let mut device = open_warp().expect("native WARP, no backend fallback");
    let init_ms = start.elapsed().as_secs_f64() * 1000.0;
    let source = r#"
struct Params { base: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> input: array<u32>;
@group(0) @binding(2) var<storage, read_write> output: array<u32>;
@compute @workgroup_size(8) fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    output[id.x] = input[id.x] + params.base;
}
"#;
    let shader_start = Instant::now();
    let shader = compile_wgsl(source, "cs", Stage::Compute).expect("WGSL -> SM5 HLSL -> FXC");
    let vs = compile_wgsl(TRIANGLE, "vs", Stage::Vertex).expect("vertex shader");
    let ps = compile_wgsl(TRIANGLE, "ps", Stage::Fragment).expect("pixel shader");
    let sampled = compile_wgsl(
        r#"
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var tex_sampler: sampler;
@fragment fn sample(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureSampleLevel(picture, tex_sampler, p.xy / vec2(16.0), 0.0);
}
"#,
        "sample",
        Stage::Fragment,
    )
    .expect("SM5 direct sampler slots, no sampler heap");
    let vertex_input = compile_wgsl(
        r#"
@vertex fn vs_buffer(@location(0) p: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(p, 0.0, 1.0);
}
"#,
        "vs_buffer",
        Stage::Vertex,
    )
    .expect("vertex input shader");
    let shader_ms = shader_start.elapsed().as_secs_f64() * 1000.0;
    let pipeline_start = Instant::now();
    let compute = device.compute_pipeline(&shader).expect("compute pipeline");
    let attributes = [wgt::VertexAttribute {
        format: wgt::VertexFormat::Float32x2,
        offset: 0,
        shader_location: 0,
    }];
    let layout = [crate::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgt::VertexStepMode::Vertex,
        attributes: &attributes,
    }];
    let render = device
        .render_pipeline_with_layout(&vertex_input, &ps, &layout)
        .expect("vertex-input render pipeline");
    let sample = device
        .render_pipeline(&vs, &sampled)
        .expect("sample pipeline");
    let pipeline_ms = pipeline_start.elapsed().as_secs_f64() * 1000.0;
    let uniform = device
        .buffer(
            BufferKind::Uniform,
            &[42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        )
        .unwrap();
    let input_data: Vec<u8> = (0u32..64).flat_map(u32::to_le_bytes).collect();
    let input = device.buffer(BufferKind::Storage, &input_data).unwrap();
    let output = device.buffer(BufferKind::Storage, &vec![0; 256]).unwrap();
    let copied = device.buffer(BufferKind::Storage, &vec![0; 256]).unwrap();
    let texture = device.texture_rgba8(16, 16).unwrap();
    let sampled_target = device.texture_rgba8(16, 16).unwrap();
    let sampler = device.sampler().unwrap();
    let vertices: Vec<u8> = [-1.0f32, -1.0, -1.0, 3.0, 3.0, -1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let vertices = device.buffer(BufferKind::Vertex, &vertices).unwrap();
    let indices = device
        .buffer(BufferKind::Index, &[0, 0, 1, 0, 2, 0, 0, 0])
        .unwrap();
    let mut encoder = device.encoder().unwrap();
    encoder.begin_compute(&compute);
    encoder
        .uniform(Stage::Compute, slot(&shader, 0), &uniform)
        .unwrap();
    encoder.read_storage(slot(&shader, 1), &input).unwrap();
    assert!(
        encoder.storage(7, &input).is_err(),
        "reject SRV/UAV alias in one pass"
    );
    encoder.storage(slot(&shader, 2), &output).unwrap();
    encoder.dispatch([8, 1, 1]).unwrap();
    encoder.copy_buffer(&output, &copied).unwrap();
    encoder.begin_render(&render, &texture, [0.0, 0.0, 0.0, 1.0]);
    assert!(
        encoder.sampled_texture(0, &texture).is_err(),
        "reject render target feedback"
    );
    encoder.vertex_buffer(0, &vertices, 0).unwrap();
    encoder
        .index_buffer(&indices, wgt::IndexFormat::Uint16, 0)
        .unwrap();
    assert!(encoder.draw_indexed(0..5, 0, 0..1).is_err());
    encoder.draw_indexed(0..3, 0, 0..1).unwrap();
    encoder.begin_render(&sample, &sampled_target, [0.0, 0.0, 0.0, 1.0]);
    encoder
        .sampled_texture(slot(&sampled, 0), &texture)
        .unwrap();
    encoder.sampler(slot(&sampled, 1), &sampler).unwrap();
    encoder.draw(3).unwrap();
    assert_eq!((encoder.draw_calls, encoder.dispatches), (2, 1));
    device
        .submit(encoder.finish().unwrap())
        .unwrap()
        .wait(&mut device, Duration::from_secs(10))
        .unwrap();
    let bytes = device.read_buffer(&copied).unwrap();
    for (i, value) in bytes.chunks_exact(4).enumerate() {
        assert_eq!(u32::from_le_bytes(value.try_into().unwrap()), i as u32 + 42);
    }
    let pixels = device.read_rgba8(&sampled_target).unwrap();
    assert!(
        pixels.chunks_exact(4).all(|p| p == [255, 0, 255, 255]),
        "every rendered/sampled pixel must be magenta"
    );
    assert!(compile_wgsl("bad WGSL", "cs", Stage::Compute).is_err());
    assert!(device.buffer(BufferKind::Uniform, &[0; 4]).is_err());
    assert!(device.texture_rgba8(0, 16).is_err());
    unsafe {
        device.device.GetDeviceRemovedReason().unwrap();
    }
    if let Ok(path) = std::env::var("WGPU_DX11_METRICS") {
        std::fs::write(path, format!(r#"{{"backend":"D3D11 Native","adapter":"WARP","hal_registered":false,"device_ms":{init_ms},"shader_ms":{shader_ms},"pipeline_ms":{pipeline_ms},"pipeline_count":3,"draw_calls":2,"dispatches":1,"buffer_readback_ok":true,"texture_readback_ok":true,"ram_bytes":null,"vram_bytes":null,"gpu_benchmark":false}}"#)).unwrap();
    }
}

#[test]
#[ignore = "requires a native Windows desktop and D3D11 WARP"]
fn native_warp_presentation_resize() {
    use windows::{
        core::w,
        Win32::{Foundation::HWND, UI::WindowsAndMessaging as win},
    };
    struct Window(HWND);
    impl Drop for Window {
        fn drop(&mut self) {
            let _ = unsafe { win::DestroyWindow(self.0) };
        }
    }
    let window = Window(unsafe {
        win::CreateWindowExW(
            win::WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Native D3D11 validation"),
            win::WS_OVERLAPPEDWINDOW,
            0,
            0,
            128,
            128,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    });
    unsafe {
        let _ = win::ShowWindow(window.0, win::SW_SHOWNOACTIVATE);
    }
    let mut device = open_warp().unwrap();
    let mut surface = unsafe { device.swapchain(window.0, 64, 64).unwrap() };
    let vs = compile_wgsl(TRIANGLE, "vs", Stage::Vertex).unwrap();
    let ps = compile_wgsl(TRIANGLE, "ps", Stage::Fragment).unwrap();
    let pipeline = device.render_pipeline(&vs, &ps).unwrap();
    for size in [64, 96] {
        if size != 64 {
            surface.resize(&mut device, size, size).unwrap();
        }
        let target = surface.target(&device).unwrap();
        let mut encoder = device.encoder().unwrap();
        encoder.begin_render(&pipeline, &target, [0.0, 0.0, 0.0, 1.0]);
        encoder.draw(3).unwrap();
        device
            .submit(encoder.finish().unwrap())
            .unwrap()
            .wait(&mut device, Duration::from_secs(10))
            .unwrap();
        assert!(
            surface.present(&mut device, false).unwrap(),
            "occlusion does not count as successful presentation"
        );
        drop(target);
    }
}

fn native_texture_desc(format: wgt::TextureFormat) -> crate::TextureDescriptor<'static> {
    crate::TextureDescriptor {
        label: None,
        size: wgt::Extent3d {
            width: 8,
            height: 8,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgt::TextureDimension::D2,
        format,
        usage: wgt::TextureUses::RESOURCE
            | wgt::TextureUses::COLOR_TARGET
            | wgt::TextureUses::COPY_SRC,
        memory_flags: crate::MemoryFlags::empty(),
        view_formats: Vec::new(),
    }
}

fn native_view_desc(
    format: wgt::TextureFormat,
    usage: wgt::TextureUses,
) -> crate::TextureViewDescriptor<'static> {
    crate::TextureViewDescriptor {
        label: None,
        format,
        dimension: wgt::TextureViewDimension::D2,
        usage,
        range: wgt::ImageSubresourceRange {
            aspect: wgt::TextureAspect::All,
            base_mip_level: 0,
            mip_level_count: Some(1),
            base_array_layer: 0,
            array_layer_count: Some(1),
        },
    }
}

#[test]
#[ignore = "requires native Windows D3D11 WARP"]
fn native_warp_texture_compatibility() {
    use wgt::{
        TextureDimension as D, TextureFormat as F, TextureUses as U, TextureViewDimension as V,
    };
    use windows::Win32::Graphics::Direct3D11 as d3d;
    let mut device = open_warp().unwrap();
    let caps = device.texture_capabilities(F::Rgba8Unorm).unwrap();
    assert!(
        caps.texture_1d
            && caps.texture_2d
            && caps.texture_3d
            && caps.sampled
            && caps.render_attachment
    );
    assert!(caps.sample_counts & 4 != 0);
    assert!(device.texture_capabilities(F::R64Uint).is_err());

    let mut desc = native_texture_desc(F::Rgba8Unorm);
    desc.size.depth_or_array_layers = 2;
    desc.mip_level_count = 3;
    let array = device.create_native_texture(&desc).unwrap();
    for layer in 0..2 {
        for mip in 0..3 {
            let mut view_desc = native_view_desc(desc.format, U::COLOR_TARGET | U::RESOURCE);
            view_desc.dimension = V::D2Array;
            view_desc.range.base_array_layer = layer;
            view_desc.range.base_mip_level = mip;
            let view = device
                .create_native_texture_view(&array, &view_desc)
                .unwrap();
            unsafe {
                device.context.ClearRenderTargetView(
                    view.rtv.as_ref().unwrap(),
                    &[layer as f32, (mip % 2) as f32, 1.0, 1.0],
                );
            }
        }
    }
    for layer in 0..2 {
        for mip in 0..3 {
            let bytes = device.read_native_subresource(&array, mip, layer).unwrap();
            assert_eq!(bytes.len(), (8usize >> mip).pow(2) * 4);
            assert!(bytes
                .chunks_exact(4)
                .all(|p| p == [layer as u8 * 255, (mip % 2) as u8 * 255, 255, 255]));
        }
    }
    let mut invalid = native_view_desc(desc.format, U::RESOURCE);
    invalid.dimension = V::D2Array;
    invalid.range.base_array_layer = 2;
    assert!(device.create_native_texture_view(&array, &invalid).is_err());
    invalid.range.base_array_layer = 0;
    invalid.range.base_mip_level = 3;
    assert!(device.create_native_texture_view(&array, &invalid).is_err());

    for (dimension, height, depth) in [(D::D1, 1, 1), (D::D3, 4, 4)] {
        let mut desc = native_texture_desc(F::Rgba8Unorm);
        desc.dimension = dimension;
        desc.size = wgt::Extent3d {
            width: 4,
            height,
            depth_or_array_layers: depth,
        };
        desc.usage = U::RESOURCE | U::COPY_SRC | U::COPY_DST | U::STORAGE_WRITE_ONLY;
        let texture = device.create_native_texture(&desc).unwrap();
        let data = vec![37u8; 4 * height as usize * depth as usize * 4];
        unsafe {
            device.context.UpdateSubresource(
                &texture.raw,
                0,
                None,
                data.as_ptr().cast(),
                16,
                16 * height,
            );
        }
        assert_eq!(
            device.read_native_subresource(&texture, 0, 0).unwrap(),
            data
        );
        let mut view_desc = native_view_desc(desc.format, U::RESOURCE | U::STORAGE_WRITE_ONLY);
        view_desc.dimension = if dimension == D::D1 { V::D1 } else { V::D3 };
        let view = device
            .create_native_texture_view(&texture, &view_desc)
            .unwrap();
        assert!(view.srv.is_some() && view.uav.is_some());
    }

    for (dimension, layers) in [(V::Cube, 6), (V::CubeArray, 12)] {
        let mut desc = native_texture_desc(F::Rgba8Unorm);
        desc.size.depth_or_array_layers = layers;
        let cube = device.create_native_texture(&desc).unwrap();
        let mut view_desc = native_view_desc(desc.format, U::RESOURCE);
        view_desc.dimension = dimension;
        view_desc.range.array_layer_count = Some(layers);
        assert!(device
            .create_native_texture_view(&cube, &view_desc)
            .unwrap()
            .srv
            .is_some());
    }

    let mut desc = native_texture_desc(F::Bc1RgbaUnorm);
    desc.usage = U::RESOURCE | U::COPY_SRC | U::COPY_DST;
    let bc = device.create_native_texture(&desc).unwrap();
    let compressed: Vec<u8> = (0..32).collect();
    unsafe {
        device
            .context
            .UpdateSubresource(&bc.raw, 0, None, compressed.as_ptr().cast(), 16, 32);
    }
    assert_eq!(
        device.read_native_subresource(&bc, 0, 0).unwrap(),
        compressed
    );

    let mut desc = native_texture_desc(F::Bgra8Unorm);
    desc.view_formats.push(F::Bgra8UnormSrgb);
    let texture = device.create_native_texture(&desc).unwrap();
    let view = device
        .create_native_texture_view(
            &texture,
            &native_view_desc(F::Bgra8UnormSrgb, U::COLOR_TARGET | U::RESOURCE),
        )
        .unwrap();
    unsafe {
        device
            .context
            .ClearRenderTargetView(view.rtv.as_ref().unwrap(), &[1.0, 0.0, 0.0, 1.0]);
    }
    assert!(device
        .read_native_subresource(&texture, 0, 0)
        .unwrap()
        .chunks_exact(4)
        .all(|p| p == [0, 0, 255, 255]));

    let mut ms_desc = native_texture_desc(F::Rgba8Unorm);
    ms_desc.sample_count = 4;
    ms_desc.usage = U::COLOR_TARGET;
    let msaa = device.create_native_texture(&ms_desc).unwrap();
    let view = device
        .create_native_texture_view(&msaa, &native_view_desc(ms_desc.format, U::COLOR_TARGET))
        .unwrap();
    assert_eq!(view.sample_count(), 4);
    assert_eq!(view.format(), F::Rgba8Unorm);
    let target = device
        .create_native_texture(&native_texture_desc(F::Rgba8Unorm))
        .unwrap();
    unsafe {
        device
            .context
            .ClearRenderTargetView(view.rtv.as_ref().unwrap(), &[0.0, 1.0, 0.0, 1.0]);
        device.context.ResolveSubresource(
            &target.raw,
            0,
            &msaa.raw,
            0,
            Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
        );
    }
    assert!(device
        .read_native_subresource(&target, 0, 0)
        .unwrap()
        .chunks_exact(4)
        .all(|p| p == [0, 255, 0, 255]));
    assert!(device.read_native_subresource(&msaa, 0, 0).is_err());
    ms_desc.mip_level_count = 2;
    assert!(device.create_native_texture(&ms_desc).is_err());
    ms_desc.mip_level_count = 1;
    ms_desc.usage |= U::STORAGE_WRITE_ONLY;
    assert!(device.create_native_texture(&ms_desc).is_err());

    let mut desc = native_texture_desc(F::Depth32Float);
    desc.usage = U::DEPTH_STENCIL_WRITE | U::RESOURCE;
    let depth = device.create_native_texture(&desc).unwrap();
    let dsv = device
        .create_native_texture_view(
            &depth,
            &native_view_desc(desc.format, U::DEPTH_STENCIL_WRITE),
        )
        .unwrap();
    unsafe {
        device.context.ClearDepthStencilView(
            dsv.dsv.as_ref().unwrap(),
            d3d::D3D11_CLEAR_DEPTH.0,
            0.25,
            0,
        );
    }
    let sampled = device
        .create_native_texture_view(&depth, &native_view_desc(desc.format, U::RESOURCE))
        .unwrap();
    let vs = compile_wgsl(TRIANGLE, "vs", Stage::Vertex).unwrap();
    let ps = compile_wgsl(
        r#"
@group(0) @binding(0) var depth: texture_depth_2d;
@fragment fn ps(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4(textureLoad(depth, vec2<i32>(p.xy), 0), 0.0, 0.0, 1.0);
}"#,
        "ps",
        Stage::Fragment,
    )
    .unwrap();
    let pipeline = device.render_pipeline(&vs, &ps).unwrap();
    let output = device.texture_rgba8(8, 8).unwrap();
    let mut encoder = device.encoder().unwrap();
    encoder.begin_render(&pipeline, &output, [0.0; 4]);
    encoder.sampled_view(slot(&ps, 0), &sampled).unwrap();
    encoder.draw(3).unwrap();
    device
        .submit(encoder.finish().unwrap())
        .unwrap()
        .wait(&mut device, Duration::from_secs(10))
        .unwrap();
    assert!(device
        .read_rgba8(&output)
        .unwrap()
        .chunks_exact(4)
        .all(|p| p == [64, 0, 0, 255]));
    if let Ok(path) = std::env::var("WGPU_DX11_COMPATIBILITY") {
        std::fs::write(path, format!(r#"{{"backend":"D3D11 Native","adapter":"WARP","objective":"compatibility","hal_registered":false,"game_integrated":false,"texture_1d":true,"texture_3d":true,"mip_array_readback":true,"cube_views":true,"bc1_readback":true,"srgb_views":true,"depth_sampling":true,"msaa_resolve":true,"rgba8_sample_counts":{}}}"#, caps.sample_counts)).unwrap();
    }
}

#[test]
#[ignore = "requires native Windows D3D11 WARP"]
fn native_warp_timeline_and_pipeline_constants() {
    let mut device = open_warp().unwrap();
    let source = r#"
override value: u32 = 3u;
@group(0) @binding(0) var<storage, read_write> output: array<u32>;
@group(1) @binding(0) var irrelevant: sampler;
@compute @workgroup_size(1) fn selected() { output[0] = value; }
@compute @workgroup_size(1) fn other() { output[0] = 99u; }
"#;
    let module = naga::front::wgsl::parse_str(source).unwrap();
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .unwrap();
    let constants = [("value".into(), 17.0)].into_iter().collect();
    let shader =
        compile_naga(&module, &info, "selected", Stage::Compute, &constants, true).unwrap();
    assert_eq!(
        shader.bindings.len(),
        1,
        "unused bindings must not consume SM5 slots"
    );
    let pipeline = device.compute_pipeline(&shader).unwrap();
    let first = device.buffer(BufferKind::Storage, &[0; 16]).unwrap();
    let second = device.buffer(BufferKind::Storage, &[0; 16]).unwrap();
    let mut encoder = device.encoder().unwrap();
    encoder.begin_compute(&pipeline);
    encoder.storage(slot(&shader, 0), &first).unwrap();
    encoder.dispatch([1, 1, 1]).unwrap();
    let mut timeline = device.timeline_fence(0);
    device
        .submit_timeline(encoder.finish().unwrap(), &mut timeline, 2)
        .unwrap();
    let mut encoder = device.encoder().unwrap();
    encoder.copy_buffer(&first, &second).unwrap();
    device
        .submit_timeline(encoder.finish().unwrap(), &mut timeline, 7)
        .unwrap();
    assert!(timeline
        .wait(&mut device, 7, Some(Duration::from_secs(10)))
        .unwrap());
    assert_eq!(timeline.completed_value(&mut device).unwrap(), 7);
    assert!(timeline.wait(&mut device, 2, Some(Duration::ZERO)).unwrap());
    assert!(timeline.wait(&mut device, 8, Some(Duration::ZERO)).is_err());
    let data = device.read_buffer(&second).unwrap();
    assert_eq!(u32::from_le_bytes(data[..4].try_into().unwrap()), 17);
    let commands = device.encoder().unwrap().finish().unwrap();
    assert!(device.submit_timeline(commands, &mut timeline, 7).is_err());
    let mut foreign = open_warp().unwrap();
    assert!(timeline.completed_value(&mut foreign).is_err());
    assert!(foreign
        .submit(device.encoder().unwrap().finish().unwrap())
        .is_err());
}

#[test]
#[ignore = "requires native Windows D3D11 WARP"]
fn native_warp_sampler_compatibility() {
    use windows::Win32::Graphics::Direct3D11 as d3d;
    let device = open_warp().unwrap();
    let mut desc = crate::SamplerDescriptor {
        label: None,
        address_modes: [
            wgt::AddressMode::Repeat,
            wgt::AddressMode::MirrorRepeat,
            wgt::AddressMode::ClampToEdge,
        ],
        min_filter: wgt::FilterMode::Nearest,
        mag_filter: wgt::FilterMode::Nearest,
        mipmap_filter: wgt::MipmapFilterMode::Nearest,
        lod_clamp: 1.0..4.0,
        compare: None,
        anisotropy_clamp: 1,
        border_color: None,
    };
    for filter in [0, 1, 4, 5, 16, 17, 20, 21] {
        desc.min_filter = if filter & 16 != 0 {
            wgt::FilterMode::Linear
        } else {
            wgt::FilterMode::Nearest
        };
        desc.mag_filter = if filter & 4 != 0 {
            wgt::FilterMode::Linear
        } else {
            wgt::FilterMode::Nearest
        };
        desc.mipmap_filter = if filter & 1 != 0 {
            wgt::MipmapFilterMode::Linear
        } else {
            wgt::MipmapFilterMode::Nearest
        };
        let sampler = device.native_sampler(&desc).unwrap();
        let mut raw = d3d::D3D11_SAMPLER_DESC::default();
        unsafe {
            sampler.GetDesc(&mut raw);
        }
        assert_eq!(raw.Filter.0, filter);
        assert_eq!(raw.AddressU, d3d::D3D11_TEXTURE_ADDRESS_WRAP);
        assert_eq!(raw.AddressV, d3d::D3D11_TEXTURE_ADDRESS_MIRROR);
        assert_eq!(raw.AddressW, d3d::D3D11_TEXTURE_ADDRESS_CLAMP);
        assert_eq!((raw.MinLOD, raw.MaxLOD), (1.0, 4.0));
    }
    desc.anisotropy_clamp = 16;
    desc.compare = Some(wgt::CompareFunction::LessEqual);
    desc.address_modes = [wgt::AddressMode::ClampToBorder; 3];
    desc.border_color = Some(wgt::SamplerBorderColor::OpaqueWhite);
    let sampler = device.native_sampler(&desc).unwrap();
    let mut raw = d3d::D3D11_SAMPLER_DESC::default();
    unsafe {
        sampler.GetDesc(&mut raw);
    }
    assert_eq!(raw.Filter, d3d::D3D11_FILTER_COMPARISON_ANISOTROPIC);
    assert_eq!(raw.MaxAnisotropy, 16);
    assert_eq!(raw.ComparisonFunc, d3d::D3D11_COMPARISON_LESS_EQUAL);
    assert_eq!(raw.BorderColor, [1.0; 4]);
    desc.lod_clamp.start = f32::NAN;
    assert!(device.native_sampler(&desc).is_err());
    desc.lod_clamp.start = 5.0;
    assert!(device.native_sampler(&desc).is_err());
    desc.lod_clamp.start = 0.0;
    desc.anisotropy_clamp = 17;
    assert!(device.native_sampler(&desc).is_err());
    desc.anisotropy_clamp = 16;
    desc.min_filter = wgt::FilterMode::Nearest;
    assert!(device.native_sampler(&desc).is_err());
}
