// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{required, Error, NativeDevice, Result};
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::ffi::CString;
use windows::{
    core::PCSTR,
    Win32::Graphics::{
        Direct3D::{self, Fxc},
        Direct3D11 as d3d,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingClass {
    Uniform,
    ReadOnly,
    Storage,
    Sampler,
}
#[derive(Clone, Copy, Debug)]
pub struct BindingSlot {
    pub binding: naga::ResourceBinding,
    pub class: BindingClass,
    pub slot: u32,
}

pub struct Shader {
    pub stage: naga::ShaderStage,
    pub bindings: Vec<BindingSlot>,
    code: Direct3D::ID3DBlob,
}
impl Shader {
    pub fn bytecode(&self) -> &[u8] {
        unsafe {
            core::slice::from_raw_parts(
                self.code.GetBufferPointer().cast(),
                self.code.GetBufferSize(),
            )
        }
    }
}

pub fn compile_wgsl(source: &str, entry: &str, stage: naga::ShaderStage) -> Result<Shader> {
    use naga::back::hlsl;
    use naga::{AddressSpace, StorageAccess, TypeInner};
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|e| Error::Invalid(e.emit_to_string(source)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|e| Error::Invalid(format!("WGSL validation: {e}")))?;
    let mut options = hlsl::Options {
        shader_model: hlsl::ShaderModel::V5_0,
        fake_missing_bindings: false,
        ..Default::default()
    };
    let mut counts = [0u32; 4];
    let mut bindings = Vec::new();
    for (_, global) in module.global_variables.iter() {
        let Some(binding) = global.binding else {
            continue;
        };
        let class = match (global.space, &module.types[global.ty].inner) {
            (AddressSpace::Uniform, _) => BindingClass::Uniform,
            (AddressSpace::Storage { access }, _) if access.contains(StorageAccess::STORE) => {
                BindingClass::Storage
            }
            (AddressSpace::Storage { .. }, _) => BindingClass::ReadOnly,
            (_, TypeInner::Sampler { .. }) => BindingClass::Sampler,
            (
                _,
                TypeInner::Image {
                    class: naga::ImageClass::Storage { .. },
                    ..
                },
            ) => BindingClass::Storage,
            (_, TypeInner::Image { .. }) => BindingClass::ReadOnly,
            _ => {
                return Err(Error::Invalid(
                    "D3D11 binding arrays and external resources are not implemented".into(),
                ))
            }
        };
        let (index, limit) = match class {
            BindingClass::Uniform => (0, 14),
            BindingClass::ReadOnly => (1, 128),
            BindingClass::Storage => (2, 8),
            BindingClass::Sampler => (3, 16),
        };
        let slot = counts[index];
        if slot >= limit {
            return Err(Error::Invalid(format!(
                "D3D11 {class:?} slot limit exceeded"
            )));
        }
        counts[index] += 1;
        options.binding_map.insert(
            binding,
            hlsl::BindTarget {
                space: 0,
                register: slot,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: true,
            },
        );
        bindings.push(BindingSlot {
            binding,
            class,
            slot,
        });
    }
    let pipeline = hlsl::PipelineOptions {
        entry_point: Some((stage, entry.to_string())),
    };
    let mut hlsl = String::new();
    let reflection = hlsl::Writer::new(&mut hlsl, &options, &pipeline)
        .write(&module, &info, None)
        .map_err(|e| Error::Invalid(format!("SM5 HLSL translation: {e}")))?;
    let name = reflection
        .entry_point_names
        .into_iter()
        .next()
        .ok_or_else(|| Error::Invalid("missing HLSL entry point".into()))?
        .map_err(|e| Error::Invalid(format!("HLSL entry point: {e}")))?;
    let entry = CString::new(name).map_err(|e| Error::Invalid(format!("entry point: {e}")))?;
    let target = match stage {
        naga::ShaderStage::Vertex => c"vs_5_0",
        naga::ShaderStage::Fragment => c"ps_5_0",
        naga::ShaderStage::Compute => c"cs_5_0",
        _ => {
            return Err(Error::Invalid(
                "D3D11 supports vertex, fragment and compute stages only".into(),
            ))
        }
    };
    let (mut code, mut errors) = (None, None);
    let result = unsafe {
        Fxc::D3DCompile(
            hlsl.as_ptr().cast(),
            hlsl.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            PCSTR(target.as_ptr().cast()),
            Fxc::D3DCOMPILE_ENABLE_STRICTNESS | Fxc::D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = result {
        let diagnostic = errors
            .as_ref()
            .map(|b| unsafe {
                String::from_utf8_lossy(core::slice::from_raw_parts(
                    b.GetBufferPointer().cast(),
                    b.GetBufferSize(),
                ))
                .into_owned()
            })
            .unwrap_or_default();
        return Err(Error::Invalid(format!("FXC {e}: {diagnostic}")));
    }
    Ok(Shader {
        stage,
        bindings,
        code: required(code, "compiled shader")?,
    })
}

pub struct ComputePipeline {
    pub(super) raw: d3d::ID3D11ComputeShader,
}
pub struct RenderPipeline {
    pub(super) vertex: d3d::ID3D11VertexShader,
    pub(super) fragment: d3d::ID3D11PixelShader,
    pub(super) rasterizer: d3d::ID3D11RasterizerState,
}
impl NativeDevice {
    pub fn compute_pipeline(&self, shader: &Shader) -> Result<ComputePipeline> {
        if shader.stage != naga::ShaderStage::Compute {
            return Err(Error::Invalid("compute stage required".into()));
        }
        let mut raw = None;
        unsafe {
            self.device
                .CreateComputeShader(shader.bytecode(), None, Some(&mut raw))?;
        }
        Ok(ComputePipeline {
            raw: required(raw, "compute shader")?,
        })
    }
    pub fn render_pipeline(&self, vertex: &Shader, fragment: &Shader) -> Result<RenderPipeline> {
        if vertex.stage != naga::ShaderStage::Vertex
            || fragment.stage != naga::ShaderStage::Fragment
        {
            return Err(Error::Invalid("vertex and fragment stages required".into()));
        }
        let (mut vs, mut ps, mut rasterizer) = (None, None, None);
        unsafe {
            self.device
                .CreateVertexShader(vertex.bytecode(), None, Some(&mut vs))?;
            self.device
                .CreatePixelShader(fragment.bytecode(), None, Some(&mut ps))?;
            self.device.CreateRasterizerState(
                &d3d::D3D11_RASTERIZER_DESC {
                    FillMode: d3d::D3D11_FILL_SOLID,
                    CullMode: d3d::D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut rasterizer),
            )?;
        }
        Ok(RenderPipeline {
            vertex: required(vs, "vertex shader")?,
            fragment: required(ps, "pixel shader")?,
            rasterizer: required(rasterizer, "rasterizer")?,
        })
    }
}
