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
        let desc = d3d::D3D11_SAMPLER_DESC {
            Filter: d3d::D3D11_FILTER_MIN_MAG_MIP_POINT,
            AddressU: d3d::D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: d3d::D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: d3d::D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: d3d::D3D11_COMPARISON_NEVER,
            MaxLOD: f32::MAX,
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
