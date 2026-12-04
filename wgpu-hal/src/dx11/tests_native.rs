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
