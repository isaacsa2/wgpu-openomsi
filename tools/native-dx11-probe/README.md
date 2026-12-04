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
