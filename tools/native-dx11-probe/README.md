# Native DX11 experimental baseline

This probe is not a wgpu HAL implementation. It establishes a direct D3D11 baseline without ANGLE, wgpu, or fallback between hardware and WARP.

Base: exact openOMSI dependency pin 2c7697d2c41b49bd56771df049d367c3d43e1b00 (wgpu 29.0.4 upstream plus openOMSI patches).
Game main verified at 4ae0ac6c308a7d59ed591b6f75ab10ae8a052b84. Preserve all existing patches; no wgpu version upgrade.

## Historical references

- [wgpu removal PR #4828](https://github.com/gfx-rs/wgpu/pull/4828)
- [Pre-removal HAL source](https://github.com/gfx-rs/wgpu/tree/12869e36fedec1bcea60a025795bb511f9967852/wgpu-hal/src/dx11)
- [gfx historical implementation](https://github.com/gfx-rs/gfx)

The six historical HAL files have 90 todo!/unimplemented! occurrences (mod 5, adapter 4, command 41, device 38, instance 2, library 0). Treat the old instance/library/adapter code as a reference, not a functioning renderer. Audit gfx-backend-dx11 separately before copying any code; preserve upstream licensing and attribution.

## Run on Windows

In an x64 Native Tools Command Prompt for Visual Studio with Windows SDK installed:

```bat
cl /nologo /EHsc /O2 tools\native-dx11-probe\probe.cpp /Fe:dx11-probe.exe d3d11.lib d3dcompiler.lib
dx11-probe.exe hardware
dx11-probe.exe warp
```

The probe requests FL11_0 explicitly, compiles SM5 vertex and pixel shaders, draws an offscreen triangle, and validates a magenta pixel via readback. Failure exits nonzero. JSON records device creation, shader compilation and draw/readback wall times in milliseconds. These are diagnostic timings, not FPS or GPU-only timings. Hardware mode uses the default hardware adapter; multi-GPU selection remains future work. WARP is a functional control, not a hardware performance comparator.

## Port gates

1. Restore adapter/device creation in current HAL using windows 0.62 bindings.
2. Implement resources, views, pipelines, bindings, command submission, hazards and fences; accurately expose capabilities.
3. Validate Naga HLSL SM5 generation and FXC on real shader cases.
4. Implement DXGI surface/presentation and integrate backend flags through types/core/wgpu.
5. Run native WARP conformance and hardware tests, then integrate game behind opt-in selection. No ANGLE fallback in native tests.

Keep CI manual and Windows x64 only during development. Do not publish a functional DX11 backend flag until implementation and tests justify it. No upstream modifications.

## Rust resource/command checkpoint

The opt-in `wgpu_hal::dx11` module now provides actual initialized uniform/storage/vertex/index buffers, raw SRV/UAVs, RGBA8 targets, samplers, WGSL -> Naga SM5 HLSL -> FXC shaders, render/compute objects, vertex layouts and indexed/instanced draws (using existing DXGI format conversions), deferred command lists, per-pass read/write hazard rejection, buffer copies, staging readback, GPU event-query completion with bounded waits, and DXGI HWND presentation/resizing. The SM5.0 Naga path binds samplers directly (SM5.1+ keeps the existing sampler heap).

The reduced Windows workflow runs native WARP tests, verifies 64 computed values and every pixel after drawing and sampling a magenta triangle, rejects feedback hazards/invalid inputs, and validates presentation before/after resize. Occlusion is not successful presentation. Optional `WGPU_DX11_METRICS` writes startup/shader/pipeline wall times, pipeline/draw/dispatch counts and readback status. WARP timings are functional diagnostics, not GPU performance results. The artifact contains a test executable and metrics, not openOMSI.

These primitives intentionally do not claim HAL registration or WebGPU conformance. Missing integration includes full HAL trait contracts, dynamic offsets, attachment formats/depth/MSAA, complete binding and texture operations, capability reporting, robust timeline/resource retirement, and core/public backend dispatch. Until those contracts are implemented and validated, `Backends::DX11` and a game pin would advertise a renderer that cannot run the game. No experimental game PR/build is claimed yet.

Historical sources inspected at this checkpoint: wgpu PR #2443 and the pre-removal DX11 directory (12869e36fedec1bcea60a025795bb511f9967852); removal PR #4828; gfx at bc77309afdb0829605982370a3e17382c5968071 (`src/backend/dx11/src/device.rs`, `shader.rs`, `lib.rs`). The gfx queue signaled CPU-side fences without GPU completion and had a successful empty wait_idle, so these primitives instead use real D3D11 event queries. Resource bind flags, raw buffer views, FXC and deferred command lists follow the native API patterns illustrated there, adapted independently to windows 0.62. Original repositories retain their MIT/Apache-2.0 licensing; new modules carry the same SPDX attribution. No legacy stub implementation was copied.
