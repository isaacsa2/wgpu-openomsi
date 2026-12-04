// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{required, Error, NativeDevice, Result};
use alloc::{vec, vec::Vec};
use core::time::Duration;
use windows::Win32::Graphics::{Direct3D11 as d3d, Dxgi::Common as dxgi};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Uniform,
    Storage,
    Vertex,
    Index,
}

pub struct Buffer {
    pub(super) raw: d3d::ID3D11Buffer,
    pub(super) size: u32,
    pub(super) kind: BufferKind,
    pub(super) srv: Option<d3d::ID3D11ShaderResourceView>,
    pub(super) uav: Option<d3d::ID3D11UnorderedAccessView>,
}

pub struct Texture {
    pub(super) raw: d3d::ID3D11Texture2D,
    pub(super) rtv: d3d::ID3D11RenderTargetView,
    pub(super) srv: d3d::ID3D11ShaderResourceView,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl NativeDevice {
    pub fn buffer(&self, kind: BufferKind, bytes: &[u8]) -> Result<Buffer> {
        let size = u32::try_from(bytes.len())
            .map_err(|_| Error::Invalid("D3D11 buffer is too large".into()))?;
        if size == 0 || size % 4 != 0 || size > 128 * 1024 * 1024 {
            return Err(Error::Invalid(
                "D3D11 baseline buffers require 4-byte alignment and at most 128 MiB".into(),
            ));
        }
        if kind == BufferKind::Uniform && (size % 16 != 0 || size > 65536) {
            return Err(Error::Invalid(
                "D3D11 uniform size must be 16-byte aligned and at most 64 KiB".into(),
            ));
        }
        let bind = match kind {
            BufferKind::Uniform => d3d::D3D11_BIND_CONSTANT_BUFFER,
            BufferKind::Storage => {
                d3d::D3D11_BIND_SHADER_RESOURCE | d3d::D3D11_BIND_UNORDERED_ACCESS
            }
            BufferKind::Vertex => d3d::D3D11_BIND_VERTEX_BUFFER,
            BufferKind::Index => d3d::D3D11_BIND_INDEX_BUFFER,
        };
        let desc = d3d::D3D11_BUFFER_DESC {
            ByteWidth: size,
            Usage: d3d::D3D11_USAGE_DEFAULT,
            BindFlags: bind.0 as u32,
            MiscFlags: if kind == BufferKind::Storage {
                d3d::D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS.0 as u32
            } else {
                0
            },
            ..Default::default()
        };
        let data = d3d::D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            ..Default::default()
        };
        let mut raw = None;
        unsafe {
            self.device
                .CreateBuffer(&desc, Some(&data), Some(&mut raw))?;
        }
        let raw = required(raw, "buffer")?;
        let (mut srv, mut uav) = (None, None);
        if kind == BufferKind::Storage {
            let srv_desc = d3d::D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: dxgi::DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION_BUFFEREX,
                Anonymous: d3d::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    BufferEx: d3d::D3D11_BUFFEREX_SRV {
                        FirstElement: 0,
                        NumElements: size / 4,
                        Flags: d3d::D3D11_BUFFEREX_SRV_FLAG_RAW.0 as u32,
                    },
                },
            };
            let uav_desc = d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC {
                Format: dxgi::DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: d3d::D3D11_UAV_DIMENSION_BUFFER,
                Anonymous: d3d::D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: d3d::D3D11_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: size / 4,
                        Flags: d3d::D3D11_BUFFER_UAV_FLAG_RAW.0 as u32,
                    },
                },
            };
            unsafe {
                self.device
                    .CreateShaderResourceView(&raw, Some(&srv_desc), Some(&mut srv))?;
                self.device
                    .CreateUnorderedAccessView(&raw, Some(&uav_desc), Some(&mut uav))?;
            }
        }
        Ok(Buffer {
            raw,
            size,
            kind,
            srv,
            uav,
        })
    }

    pub fn texture_rgba8(&self, width: u32, height: u32) -> Result<Texture> {
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err(Error::Invalid(
                "D3D11 texture dimensions outside FL11_0 limits".into(),
            ));
        }
        let desc = d3d::D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: dxgi::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: dxgi::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: d3d::D3D11_USAGE_DEFAULT,
            BindFlags: (d3d::D3D11_BIND_RENDER_TARGET | d3d::D3D11_BIND_SHADER_RESOURCE).0 as u32,
            ..Default::default()
        };
        let mut raw = None;
        unsafe {
            self.device.CreateTexture2D(&desc, None, Some(&mut raw))?;
        }
        self.wrap_target(required(raw, "texture")?, width, height)
    }

    pub(super) fn wrap_target(
        &self,
        raw: d3d::ID3D11Texture2D,
        width: u32,
        height: u32,
    ) -> Result<Texture> {
        let (mut rtv, mut srv) = (None, None);
        unsafe {
            self.device
                .CreateRenderTargetView(&raw, None, Some(&mut rtv))?;
            self.device
                .CreateShaderResourceView(&raw, None, Some(&mut srv))?;
        }
        Ok(Texture {
            raw,
            rtv: required(rtv, "render target view")?,
            srv: required(srv, "texture view")?,
            width,
            height,
        })
    }

    pub fn sampler(&self) -> Result<d3d::ID3D11SamplerState> {
        self.native_sampler(&crate::SamplerDescriptor {
            label: None,
            address_modes: [wgt::AddressMode::ClampToEdge; 3],
            mag_filter: wgt::FilterMode::Nearest,
            min_filter: wgt::FilterMode::Nearest,
            mipmap_filter: wgt::MipmapFilterMode::Nearest,
            lod_clamp: 0.0..f32::MAX,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        })
    }

    pub fn native_sampler(
        &self,
        input: &crate::SamplerDescriptor<'_>,
    ) -> Result<d3d::ID3D11SamplerState> {
        if !(1..=16).contains(&input.anisotropy_clamp)
            || !input.lod_clamp.start.is_finite()
            || !input.lod_clamp.end.is_finite()
            || input.lod_clamp.start < 0.0
            || input.lod_clamp.end < input.lod_clamp.start
            || (input.anisotropy_clamp > 1
                && (input.min_filter != wgt::FilterMode::Linear
                    || input.mag_filter != wgt::FilterMode::Linear
                    || input.mipmap_filter != wgt::MipmapFilterMode::Linear))
            || (input
                .address_modes
                .contains(&wgt::AddressMode::ClampToBorder)
                && input.border_color.is_none())
        {
            return Err(Error::Invalid(
                "invalid D3D11 sampler filter, LOD, anisotropy or border configuration".into(),
            ));
        }
        let address = |mode| match mode {
            wgt::AddressMode::ClampToEdge => d3d::D3D11_TEXTURE_ADDRESS_CLAMP,
            wgt::AddressMode::Repeat => d3d::D3D11_TEXTURE_ADDRESS_WRAP,
            wgt::AddressMode::MirrorRepeat => d3d::D3D11_TEXTURE_ADDRESS_MIRROR,
            wgt::AddressMode::ClampToBorder => d3d::D3D11_TEXTURE_ADDRESS_BORDER,
        };
        let filter = if input.anisotropy_clamp > 1 {
            0x55
        } else {
            ((input.min_filter == wgt::FilterMode::Linear) as i32) << 4
                | ((input.mag_filter == wgt::FilterMode::Linear) as i32) << 2
                | (input.mipmap_filter == wgt::MipmapFilterMode::Linear) as i32
        } | if input.compare.is_some() { 0x80 } else { 0 };
        let border = match input.border_color {
            Some(wgt::SamplerBorderColor::OpaqueWhite) => [1.0; 4],
            Some(wgt::SamplerBorderColor::OpaqueBlack) => [0.0, 0.0, 0.0, 1.0],
            _ => [0.0; 4],
        };
        let desc = d3d::D3D11_SAMPLER_DESC {
            Filter: d3d::D3D11_FILTER(filter),
            AddressU: address(input.address_modes[0]),
            AddressV: address(input.address_modes[1]),
            AddressW: address(input.address_modes[2]),
            MaxAnisotropy: input.anisotropy_clamp.into(),
            ComparisonFunc: d3d::D3D11_COMPARISON_FUNC(
                input.compare.unwrap_or(wgt::CompareFunction::Never) as i32,
            ),
            MinLOD: input.lod_clamp.start,
            MaxLOD: input.lod_clamp.end,
            BorderColor: border,
            ..Default::default()
        };
        let mut sampler = None;
        unsafe {
            self.device.CreateSamplerState(&desc, Some(&mut sampler))?;
        }
        required(sampler, "sampler")
    }

    pub fn read_buffer(&mut self, buffer: &Buffer) -> Result<Vec<u8>> {
        let desc = d3d::D3D11_BUFFER_DESC {
            ByteWidth: buffer.size,
            Usage: d3d::D3D11_USAGE_STAGING,
            CPUAccessFlags: d3d::D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        unsafe {
            self.device.CreateBuffer(&desc, None, Some(&mut staging))?;
        }
        let staging = required(staging, "readback buffer")?;
        unsafe {
            self.context.ClearState();
            self.context.CopyResource(&staging, &buffer.raw);
        }
        self.signal()?.wait(self, Duration::from_secs(10))?;
        let mut map = d3d::D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&staging, 0, d3d::D3D11_MAP_READ, 0, Some(&mut map))?;
        }
        let out = unsafe {
            core::slice::from_raw_parts(map.pData.cast::<u8>(), buffer.size as usize).to_vec()
        };
        unsafe {
            self.context.Unmap(&staging, 0);
        }
        Ok(out)
    }

    pub fn read_rgba8(&mut self, texture: &Texture) -> Result<Vec<u8>> {
        let mut desc = d3d::D3D11_TEXTURE2D_DESC::default();
        unsafe {
            texture.raw.GetDesc(&mut desc);
        }
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.Usage = d3d::D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = d3d::D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut staging))?;
        }
        let staging = required(staging, "readback texture")?;
        unsafe {
            self.context.ClearState();
            self.context.CopyResource(&staging, &texture.raw);
        }
        self.signal()?.wait(self, Duration::from_secs(10))?;
        let mut map = d3d::D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&staging, 0, d3d::D3D11_MAP_READ, 0, Some(&mut map))?;
        }
        let row = texture.width as usize * 4;
        let mut out = vec![0u8; row * texture.height as usize];
        for y in 0..texture.height as usize {
            let src = unsafe {
                core::slice::from_raw_parts(
                    map.pData.cast::<u8>().add(y * map.RowPitch as usize),
                    row,
                )
            };
            out[y * row..(y + 1) * row].copy_from_slice(src);
        }
        unsafe {
            self.context.Unmap(&staging, 0);
        }
        Ok(out)
    }
}
