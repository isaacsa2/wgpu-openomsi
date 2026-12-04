// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{required, Error, NativeDevice, Result};
use crate::auxil::dxgi::conv;
use alloc::{format, vec, vec::Vec};
use core::time::Duration;
use windows::{
    core::Interface,
    Win32::Graphics::{Direct3D, Direct3D11 as d3d, Dxgi::Common as dxgi},
};

#[derive(Clone, Copy, Debug, Default)]
pub struct TextureCapabilities {
    pub texture_1d: bool,
    pub texture_2d: bool,
    pub texture_3d: bool,
    pub sampled: bool,
    pub render_attachment: bool,
    pub storage: bool,
    pub storage_read: bool,
    pub filterable: bool,
    pub sample_counts: u32,
}

pub struct NativeTexture {
    pub(super) raw: d3d::ID3D11Resource,
    pub(super) desc: crate::TextureDescriptor<'static>,
}

pub struct NativeTextureView {
    pub(super) resource: d3d::ID3D11Resource,
    pub(super) srv: Option<d3d::ID3D11ShaderResourceView>,
    pub(super) rtv: Option<d3d::ID3D11RenderTargetView>,
    pub(super) dsv: Option<d3d::ID3D11DepthStencilView>,
    pub(super) uav: Option<d3d::ID3D11UnorderedAccessView>,
    pub(super) format: wgt::TextureFormat,
    pub(super) sample_count: u32,
}

impl NativeTextureView {
    pub fn format(&self) -> wgt::TextureFormat {
        self.format
    }
    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }
}

fn typed_format(format: wgt::TextureFormat) -> Result<dxgi::DXGI_FORMAT> {
    if matches!(
        format,
        wgt::TextureFormat::R64Uint | wgt::TextureFormat::NV12 | wgt::TextureFormat::P010
    ) {
        return Err(Error::Invalid(
            "D3D11 format requires unsupported emulation or plane views".into(),
        ));
    }
    conv::map_texture_format_failable(format)
        .ok_or_else(|| Error::Invalid(format!("D3D11 does not support {format:?}")))
}

impl NativeDevice {
    pub fn read_native_subresource(
        &mut self,
        texture: &NativeTexture,
        mip: u32,
        layer: u32,
    ) -> Result<Vec<u8>> {
        use wgt::TextureDimension as D;
        let desc = &texture.desc;
        if desc.sample_count != 1
            || mip >= desc.mip_level_count
            || layer >= desc.array_layer_count()
        {
            return Err(Error::Invalid(
                "invalid D3D11 readback subresource; resolve MSAA before mapping".into(),
            ));
        }
        let bytes_per_block = desc.format.block_copy_size(None).ok_or_else(|| {
            Error::Invalid(
                "D3D11 combined depth/stencil readback requires an aspect conversion".into(),
            )
        })? as usize;
        let (bw, bh) = desc.format.block_dimensions();
        let row_bytes = ((desc.size.width >> mip).max(1).div_ceil(bw) as usize) * bytes_per_block;
        let rows = (desc.size.height >> mip).max(1).div_ceil(bh) as usize;
        let depth = if desc.dimension == D::D3 {
            (desc.size.depth_or_array_layers >> mip).max(1) as usize
        } else {
            1
        };
        let size = row_bytes
            .checked_mul(rows)
            .and_then(|n| n.checked_mul(depth))
            .ok_or_else(|| Error::Invalid("D3D11 readback size overflow".into()))?;
        let mut output = vec![0u8; size];
        let staging: d3d::ID3D11Resource = unsafe {
            match desc.dimension {
                D::D1 => {
                    let source: d3d::ID3D11Texture1D = texture.raw.cast()?;
                    let mut desc = d3d::D3D11_TEXTURE1D_DESC::default();
                    source.GetDesc(&mut desc);
                    desc.Usage = d3d::D3D11_USAGE_STAGING;
                    desc.BindFlags = 0;
                    desc.MiscFlags = 0;
                    desc.CPUAccessFlags = d3d::D3D11_CPU_ACCESS_READ.0 as u32;
                    let mut raw = None;
                    self.device.CreateTexture1D(&desc, None, Some(&mut raw))?;
                    required(raw, "1D staging texture")?.cast()?
                }
                D::D2 => {
                    let source: d3d::ID3D11Texture2D = texture.raw.cast()?;
                    let mut desc = d3d::D3D11_TEXTURE2D_DESC::default();
                    source.GetDesc(&mut desc);
                    desc.Usage = d3d::D3D11_USAGE_STAGING;
                    desc.BindFlags = 0;
                    desc.MiscFlags = 0;
                    desc.CPUAccessFlags = d3d::D3D11_CPU_ACCESS_READ.0 as u32;
                    let mut raw = None;
                    self.device.CreateTexture2D(&desc, None, Some(&mut raw))?;
                    required(raw, "2D staging texture")?.cast()?
                }
                D::D3 => {
                    let source: d3d::ID3D11Texture3D = texture.raw.cast()?;
                    let mut desc = d3d::D3D11_TEXTURE3D_DESC::default();
                    source.GetDesc(&mut desc);
                    desc.Usage = d3d::D3D11_USAGE_STAGING;
                    desc.BindFlags = 0;
                    desc.MiscFlags = 0;
                    desc.CPUAccessFlags = d3d::D3D11_CPU_ACCESS_READ.0 as u32;
                    let mut raw = None;
                    self.device.CreateTexture3D(&desc, None, Some(&mut raw))?;
                    required(raw, "3D staging texture")?.cast()?
                }
            }
        };
        unsafe {
            self.context.ClearState();
            self.context.CopyResource(&staging, &texture.raw);
        }
        self.signal()?.wait(self, Duration::from_secs(10))?;
        let subresource = layer * desc.mip_level_count + mip;
        let mut mapped = d3d::D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.Map(
                &staging,
                subresource,
                d3d::D3D11_MAP_READ,
                0,
                Some(&mut mapped),
            )?;
        }
        let slice_bytes = (rows - 1) * mapped.RowPitch as usize + row_bytes;
        let valid_pitch = (rows == 1 || mapped.RowPitch as usize >= row_bytes)
            && (depth == 1 || mapped.DepthPitch as usize >= slice_bytes)
            && !mapped.pData.is_null();
        if valid_pitch {
            for z in 0..depth {
                for y in 0..rows {
                    let offset = (z * rows + y) * row_bytes;
                    let bytes = unsafe {
                        core::slice::from_raw_parts(
                            mapped
                                .pData
                                .cast::<u8>()
                                .add(z * mapped.DepthPitch as usize + y * mapped.RowPitch as usize),
                            row_bytes,
                        )
                    };
                    output[offset..offset + row_bytes].copy_from_slice(bytes);
                }
            }
        }
        unsafe {
            self.context.Unmap(&staging, subresource);
        }
        if !valid_pitch {
            return Err(Error::Invalid(
                "D3D11 returned an invalid mapped texture layout".into(),
            ));
        }
        Ok(output)
    }

    pub fn texture_capabilities(&self, format: wgt::TextureFormat) -> Result<TextureCapabilities> {
        let typed = typed_format(format)?;
        let support = unsafe { self.device.CheckFormatSupport(typed)? };
        let has = |flag: d3d::D3D11_FORMAT_SUPPORT| support & flag.0 as u32 != 0;
        let depth = format.is_depth_stencil_format();
        let sampled_format = if depth {
            let aspect = if format == wgt::TextureFormat::Stencil8 {
                crate::FormatAspects::STENCIL
            } else {
                crate::FormatAspects::DEPTH
            };
            conv::map_texture_format_for_srv_uav(format, aspect)
        } else {
            Some(typed)
        };
        let sampled_support = match sampled_format {
            Some(format) => unsafe { self.device.CheckFormatSupport(format)? },
            None => 0,
        };
        let mut sample_counts = 1;
        let mut support2 = d3d::D3D11_FEATURE_DATA_FORMAT_SUPPORT2 {
            InFormat: typed,
            OutFormatSupport2: 0,
        };
        let support2_available = unsafe {
            self.device
                .CheckFeatureSupport(
                    d3d::D3D11_FEATURE_FORMAT_SUPPORT2,
                    core::ptr::from_mut(&mut support2).cast(),
                    size_of_val(&support2) as u32,
                )
                .is_ok()
        };
        let storage = !depth && has(d3d::D3D11_FORMAT_SUPPORT_TYPED_UNORDERED_ACCESS_VIEW);
        let storage_read = storage
            && if support2_available {
                support2.OutFormatSupport2 & d3d::D3D11_FORMAT_SUPPORT2_UAV_TYPED_LOAD.0 as u32 != 0
            } else {
                matches!(
                    format,
                    wgt::TextureFormat::R32Float
                        | wgt::TextureFormat::R32Uint
                        | wgt::TextureFormat::R32Sint
                )
            };
        let attachment = has(if depth {
            d3d::D3D11_FORMAT_SUPPORT_DEPTH_STENCIL
        } else {
            d3d::D3D11_FORMAT_SUPPORT_RENDER_TARGET
        });
        if attachment {
            for count in [2, 4, 8, 16] {
                if unsafe { self.device.CheckMultisampleQualityLevels(typed, count)? } != 0 {
                    sample_counts |= count;
                }
            }
        }
        Ok(TextureCapabilities {
            texture_1d: has(d3d::D3D11_FORMAT_SUPPORT_TEXTURE1D),
            texture_2d: has(d3d::D3D11_FORMAT_SUPPORT_TEXTURE2D),
            texture_3d: has(d3d::D3D11_FORMAT_SUPPORT_TEXTURE3D),
            sampled: sampled_support
                & (d3d::D3D11_FORMAT_SUPPORT_SHADER_LOAD.0
                    | d3d::D3D11_FORMAT_SUPPORT_SHADER_SAMPLE.0) as u32
                != 0,
            filterable: sampled_support & d3d::D3D11_FORMAT_SUPPORT_SHADER_SAMPLE.0 as u32 != 0,
            render_attachment: attachment,
            storage,
            storage_read,
            sample_counts,
        })
    }

    pub fn create_native_texture(
        &self,
        desc: &crate::TextureDescriptor<'_>,
    ) -> Result<NativeTexture> {
        use wgt::{TextureDimension as D, TextureUses as U};
        let caps = self.texture_capabilities(desc.format)?;
        let size = desc.size;
        if size.width == 0
            || size.height == 0
            || size.depth_or_array_layers == 0
            || desc.mip_level_count == 0
            || desc.mip_level_count > size.max_mips(desc.dimension)
            || !matches!(desc.sample_count, 1 | 2 | 4 | 8 | 16)
            || caps.sample_counts & desc.sample_count == 0
        {
            return Err(Error::Invalid(
                "invalid D3D11 texture extent, mip count or sample count".into(),
            ));
        }
        let valid_dimension = match desc.dimension {
            D::D1 => {
                caps.texture_1d
                    && size.width <= 16384
                    && size.height == 1
                    && size.depth_or_array_layers == 1
                    && desc.sample_count == 1
            }
            D::D2 => {
                caps.texture_2d
                    && size.width <= 16384
                    && size.height <= 16384
                    && size.depth_or_array_layers <= 2048
            }
            D::D3 => {
                caps.texture_3d
                    && size.width <= 2048
                    && size.height <= 2048
                    && size.depth_or_array_layers <= 2048
                    && desc.sample_count == 1
            }
        };
        let storage = desc
            .usage
            .intersects(U::STORAGE_READ_ONLY | U::STORAGE_WRITE_ONLY | U::STORAGE_READ_WRITE);
        let attachment = desc
            .usage
            .intersects(U::COLOR_TARGET | U::DEPTH_STENCIL_READ | U::DEPTH_STENCIL_WRITE);
        let depth = desc.format.is_depth_stencil_format();
        if !valid_dimension
            || (desc.usage.contains(U::RESOURCE) && !caps.sampled)
            || (storage && (!caps.storage || desc.sample_count != 1))
            || (desc
                .usage
                .intersects(U::STORAGE_READ_ONLY | U::STORAGE_READ_WRITE)
                && !caps.storage_read)
            || (attachment && !caps.render_attachment)
            || (depth && (desc.dimension != D::D2 || desc.usage.contains(U::COLOR_TARGET)))
            || (!depth
                && desc
                    .usage
                    .intersects(U::DEPTH_STENCIL_READ | U::DEPTH_STENCIL_WRITE))
            || (desc.sample_count > 1 && desc.mip_level_count != 1)
            || (desc.format.is_compressed()
                && (!size.width.is_multiple_of(4) || !size.height.is_multiple_of(4)))
        {
            return Err(Error::Invalid(
                "D3D11 texture usage is unsupported on this adapter".into(),
            ));
        }
        for &view in &desc.view_formats {
            typed_format(view)?;
            if view != desc.format
                && (depth || view.remove_srgb_suffix() != desc.format.remove_srgb_suffix())
            {
                return Err(Error::Invalid(
                    "incompatible D3D11 texture view format".into(),
                ));
            }
        }
        let format = conv::map_texture_format_for_resource(
            desc.format,
            desc.usage,
            !depth && !desc.view_formats.is_empty(),
            false,
        );
        let mut bind = 0;
        if desc.usage.contains(U::RESOURCE) {
            bind |= d3d::D3D11_BIND_SHADER_RESOURCE.0 as u32;
        }
        if storage {
            bind |= d3d::D3D11_BIND_UNORDERED_ACCESS.0 as u32;
        }
        if attachment {
            bind |= if depth {
                d3d::D3D11_BIND_DEPTH_STENCIL.0
            } else {
                d3d::D3D11_BIND_RENDER_TARGET.0
            } as u32;
        }
        let raw: d3d::ID3D11Resource = unsafe {
            match desc.dimension {
                D::D1 => {
                    let mut raw = None;
                    self.device.CreateTexture1D(
                        &d3d::D3D11_TEXTURE1D_DESC {
                            Width: size.width,
                            MipLevels: desc.mip_level_count,
                            ArraySize: 1,
                            Format: format,
                            Usage: d3d::D3D11_USAGE_DEFAULT,
                            BindFlags: bind,
                            ..Default::default()
                        },
                        None,
                        Some(&mut raw),
                    )?;
                    required(raw, "1D texture")?.cast()?
                }
                D::D2 => {
                    let mut raw = None;
                    self.device.CreateTexture2D(
                        &d3d::D3D11_TEXTURE2D_DESC {
                            Width: size.width,
                            Height: size.height,
                            MipLevels: desc.mip_level_count,
                            ArraySize: size.depth_or_array_layers,
                            Format: format,
                            SampleDesc: dxgi::DXGI_SAMPLE_DESC {
                                Count: desc.sample_count,
                                Quality: 0,
                            },
                            Usage: d3d::D3D11_USAGE_DEFAULT,
                            BindFlags: bind,
                            MiscFlags: if desc.is_cube_compatible() {
                                d3d::D3D11_RESOURCE_MISC_TEXTURECUBE.0 as u32
                            } else {
                                0
                            },
                            ..Default::default()
                        },
                        None,
                        Some(&mut raw),
                    )?;
                    required(raw, "2D texture")?.cast()?
                }
                D::D3 => {
                    let mut raw = None;
                    self.device.CreateTexture3D(
                        &d3d::D3D11_TEXTURE3D_DESC {
                            Width: size.width,
                            Height: size.height,
                            Depth: size.depth_or_array_layers,
                            MipLevels: desc.mip_level_count,
                            Format: format,
                            Usage: d3d::D3D11_USAGE_DEFAULT,
                            BindFlags: bind,
                            ..Default::default()
                        },
                        None,
                        Some(&mut raw),
                    )?;
                    required(raw, "3D texture")?.cast()?
                }
            }
        };
        Ok(NativeTexture {
            raw,
            desc: crate::TextureDescriptor {
                label: None,
                size,
                mip_level_count: desc.mip_level_count,
                sample_count: desc.sample_count,
                dimension: desc.dimension,
                format: desc.format,
                usage: desc.usage,
                memory_flags: desc.memory_flags,
                view_formats: desc.view_formats.clone(),
            },
        })
    }

    pub fn create_native_texture_view(
        &self,
        texture: &NativeTexture,
        desc: &crate::TextureViewDescriptor<'_>,
    ) -> Result<NativeTextureView> {
        use wgt::{TextureDimension as D, TextureUses as U, TextureViewDimension as V};
        let parent = &texture.desc;
        typed_format(desc.format)?;
        if (desc.format != parent.format && !parent.view_formats.contains(&desc.format))
            || !parent.usage.contains(desc.usage)
        {
            return Err(Error::Invalid(
                "D3D11 view format or usage was not enabled on the texture".into(),
            ));
        }
        let range = desc.range;
        let base_mip = range.base_mip_level;
        let base_layer = range.base_array_layer;
        let mip_count = range
            .mip_level_count
            .unwrap_or(parent.mip_level_count.saturating_sub(base_mip));
        let layer_count = range
            .array_layer_count
            .unwrap_or(parent.array_layer_count().saturating_sub(base_layer));
        if mip_count == 0
            || layer_count == 0
            || base_mip
                .checked_add(mip_count)
                .is_none_or(|end| end > parent.mip_level_count)
            || base_layer
                .checked_add(layer_count)
                .is_none_or(|end| end > parent.array_layer_count())
        {
            return Err(Error::Invalid(
                "D3D11 view subresources are outside the texture".into(),
            ));
        }
        let ms = parent.sample_count > 1;
        let valid_dimension = match (parent.dimension, desc.dimension) {
            (D::D1, V::D1) | (D::D3, V::D3) => true,
            (D::D2, V::D2) => layer_count == 1 && parent.array_layer_count() == 1,
            (D::D2, V::D2Array) => true,
            (D::D2, V::Cube) => parent.is_cube_compatible() && base_layer == 0 && layer_count == 6,
            (D::D2, V::CubeArray) => {
                parent.is_cube_compatible()
                    && base_layer.is_multiple_of(6)
                    && layer_count.is_multiple_of(6)
            }
            _ => false,
        };
        if !valid_dimension {
            return Err(Error::Invalid("incompatible D3D11 view dimension".into()));
        }
        let aspects = crate::FormatAspects::new(desc.format, range.aspect);
        if aspects.is_empty() {
            return Err(Error::Invalid("invalid D3D11 view aspect".into()));
        }
        let mut out = NativeTextureView {
            resource: texture.raw.clone(),
            srv: None,
            rtv: None,
            dsv: None,
            uav: None,
            format: desc.format,
            sample_count: parent.sample_count,
        };
        if desc.usage.contains(U::RESOURCE) {
            let format =
                conv::map_texture_format_for_srv_uav(desc.format, aspects).ok_or_else(|| {
                    Error::Invalid("D3D11 sampled view must select one depth/stencil aspect".into())
                })?;
            let (dimension, data) = match desc.dimension {
                V::D1 => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURE1D,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture1D: d3d::D3D11_TEX1D_SRV {
                            MostDetailedMip: base_mip,
                            MipLevels: mip_count,
                        },
                    },
                ),
                V::D2 if ms => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURE2DMS,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DMS: d3d::D3D11_TEX2DMS_SRV {
                            UnusedField_NothingToDefine: 0,
                        },
                    },
                ),
                V::D2 => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURE2D,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: d3d::D3D11_TEX2D_SRV {
                            MostDetailedMip: base_mip,
                            MipLevels: mip_count,
                        },
                    },
                ),
                V::D2Array if ms => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURE2DMSARRAY,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DMSArray: d3d::D3D11_TEX2DMS_ARRAY_SRV {
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                ),
                V::D2Array => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURE2DARRAY,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DArray: d3d::D3D11_TEX2D_ARRAY_SRV {
                            MostDetailedMip: base_mip,
                            MipLevels: mip_count,
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                ),
                V::D3 => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURE3D,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture3D: d3d::D3D11_TEX3D_SRV {
                            MostDetailedMip: base_mip,
                            MipLevels: mip_count,
                        },
                    },
                ),
                V::Cube if base_layer == 0 => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURECUBE,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        TextureCube: d3d::D3D11_TEXCUBE_SRV {
                            MostDetailedMip: base_mip,
                            MipLevels: mip_count,
                        },
                    },
                ),
                V::Cube | V::CubeArray => (
                    Direct3D::D3D_SRV_DIMENSION_TEXTURECUBEARRAY,
                    d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        TextureCubeArray: d3d::D3D11_TEXCUBE_ARRAY_SRV {
                            MostDetailedMip: base_mip,
                            MipLevels: mip_count,
                            First2DArrayFace: base_layer,
                            NumCubes: layer_count / 6,
                        },
                    },
                ),
            };
            unsafe {
                self.device.CreateShaderResourceView(
                    &texture.raw,
                    Some(&d3d::D3D11_SHADER_RESOURCE_VIEW_DESC {
                        Format: format,
                        ViewDimension: dimension,
                        Anonymous: data,
                    }),
                    Some(&mut out.srv),
                )?;
            }
            required(out.srv.as_ref(), "shader resource view")?;
        }
        let attachment = desc
            .usage
            .intersects(U::COLOR_TARGET | U::DEPTH_STENCIL_READ | U::DEPTH_STENCIL_WRITE);
        let storage = desc
            .usage
            .intersects(U::STORAGE_READ_ONLY | U::STORAGE_WRITE_ONLY | U::STORAGE_READ_WRITE);
        if (attachment || storage) && mip_count != 1 {
            return Err(Error::Invalid(
                "D3D11 attachment/storage views select exactly one mip".into(),
            ));
        }
        if desc.usage.contains(U::COLOR_TARGET) {
            let (dimension, data) = match parent.dimension {
                D::D1 => (
                    d3d::D3D11_RTV_DIMENSION_TEXTURE1D,
                    d3d::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture1D: d3d::D3D11_TEX1D_RTV { MipSlice: base_mip },
                    },
                ),
                D::D2 if ms => (
                    d3d::D3D11_RTV_DIMENSION_TEXTURE2DMSARRAY,
                    d3d::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture2DMSArray: d3d::D3D11_TEX2DMS_ARRAY_RTV {
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                ),
                D::D2 => (
                    d3d::D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
                    d3d::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture2DArray: d3d::D3D11_TEX2D_ARRAY_RTV {
                            MipSlice: base_mip,
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                ),
                D::D3 => (
                    d3d::D3D11_RTV_DIMENSION_TEXTURE3D,
                    d3d::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture3D: d3d::D3D11_TEX3D_RTV {
                            MipSlice: base_mip,
                            FirstWSlice: 0,
                            WSize: (parent.size.depth_or_array_layers >> base_mip).max(1),
                        },
                    },
                ),
            };
            unsafe {
                self.device.CreateRenderTargetView(
                    &texture.raw,
                    Some(&d3d::D3D11_RENDER_TARGET_VIEW_DESC {
                        Format: typed_format(desc.format)?,
                        ViewDimension: dimension,
                        Anonymous: data,
                    }),
                    Some(&mut out.rtv),
                )?;
            }
            required(out.rtv.as_ref(), "render target view")?;
        }
        if desc
            .usage
            .intersects(U::DEPTH_STENCIL_READ | U::DEPTH_STENCIL_WRITE)
        {
            let (dimension, data) = if ms {
                (
                    d3d::D3D11_DSV_DIMENSION_TEXTURE2DMSARRAY,
                    d3d::D3D11_DEPTH_STENCIL_VIEW_DESC_0 {
                        Texture2DMSArray: d3d::D3D11_TEX2DMS_ARRAY_DSV {
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                )
            } else {
                (
                    d3d::D3D11_DSV_DIMENSION_TEXTURE2DARRAY,
                    d3d::D3D11_DEPTH_STENCIL_VIEW_DESC_0 {
                        Texture2DArray: d3d::D3D11_TEX2D_ARRAY_DSV {
                            MipSlice: base_mip,
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                )
            };
            let read_only = !desc.usage.contains(U::DEPTH_STENCIL_WRITE);
            let mut flags = 0;
            if read_only && desc.format.has_depth_aspect() {
                flags |= d3d::D3D11_DSV_READ_ONLY_DEPTH.0 as u32;
            }
            if read_only && desc.format.has_stencil_aspect() {
                flags |= d3d::D3D11_DSV_READ_ONLY_STENCIL.0 as u32;
            }
            unsafe {
                self.device.CreateDepthStencilView(
                    &texture.raw,
                    Some(&d3d::D3D11_DEPTH_STENCIL_VIEW_DESC {
                        Format: typed_format(desc.format)?,
                        ViewDimension: dimension,
                        Flags: flags,
                        Anonymous: data,
                    }),
                    Some(&mut out.dsv),
                )?;
            }
            required(out.dsv.as_ref(), "depth stencil view")?;
        }
        if storage {
            let (dimension, data) = match parent.dimension {
                D::D1 => (
                    d3d::D3D11_UAV_DIMENSION_TEXTURE1D,
                    d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture1D: d3d::D3D11_TEX1D_UAV { MipSlice: base_mip },
                    },
                ),
                D::D2 if desc.dimension == V::D2 => (
                    d3d::D3D11_UAV_DIMENSION_TEXTURE2D,
                    d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture2D: d3d::D3D11_TEX2D_UAV { MipSlice: base_mip },
                    },
                ),
                D::D2 => (
                    d3d::D3D11_UAV_DIMENSION_TEXTURE2DARRAY,
                    d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture2DArray: d3d::D3D11_TEX2D_ARRAY_UAV {
                            MipSlice: base_mip,
                            FirstArraySlice: base_layer,
                            ArraySize: layer_count,
                        },
                    },
                ),
                D::D3 => (
                    d3d::D3D11_UAV_DIMENSION_TEXTURE3D,
                    d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture3D: d3d::D3D11_TEX3D_UAV {
                            MipSlice: base_mip,
                            FirstWSlice: 0,
                            WSize: (parent.size.depth_or_array_layers >> base_mip).max(1),
                        },
                    },
                ),
            };
            unsafe {
                self.device.CreateUnorderedAccessView(
                    &texture.raw,
                    Some(&d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC {
                        Format: typed_format(desc.format)?,
                        ViewDimension: dimension,
                        Anonymous: data,
                    }),
                    Some(&mut out.uav),
                )?;
            }
            required(out.uav.as_ref(), "storage texture view")?;
        }
        Ok(out)
    }
}
