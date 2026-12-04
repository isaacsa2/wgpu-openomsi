// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{
    required, Buffer, BufferKind, ComputePipeline, Error, NativeDevice, NativeTextureView,
    RenderPipeline, Result, Texture,
};
use alloc::vec::Vec;
use core::time::Duration;
use std::time::Instant;
use windows::{
    core::Interface,
    Win32::Graphics::{Direct3D, Direct3D11 as d3d},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    None,
    Compute,
    Render,
}

pub struct Encoder {
    context: d3d::ID3D11DeviceContext,
    reads: Vec<usize>,
    writes: Vec<usize>,
    mode: Mode,
    strides: Vec<u32>,
    index_count: Option<u32>,
    pub draw_calls: u64,
    pub dispatches: u64,
}
pub struct CommandBuffer {
    pub(super) raw: d3d::ID3D11CommandList,
}
pub struct Fence {
    query: d3d::ID3D11Query,
}

impl NativeDevice {
    pub fn encoder(&self) -> Result<Encoder> {
        let mut context = None;
        unsafe {
            self.device.CreateDeferredContext(0, Some(&mut context))?;
        }
        Ok(Encoder {
            context: required(context, "deferred context")?,
            reads: Vec::new(),
            writes: Vec::new(),
            mode: Mode::None,
            strides: Vec::new(),
            index_count: None,
            draw_calls: 0,
            dispatches: 0,
        })
    }
    pub fn submit(&mut self, commands: CommandBuffer) -> Result<Fence> {
        unsafe {
            if commands.raw.GetDevice()? != self.device {
                return Err(Error::Invalid(
                    "D3D11 commands belong to a different device".into(),
                ));
            }
            self.device.GetDeviceRemovedReason()?;
            self.context.ExecuteCommandList(&commands.raw, false);
        }
        self.signal()
    }
    pub(super) fn signal(&mut self) -> Result<Fence> {
        let mut query = None;
        unsafe {
            self.device.CreateQuery(
                &d3d::D3D11_QUERY_DESC {
                    Query: d3d::D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                },
                Some(&mut query),
            )?;
        }
        let query = required(query, "completion query")?;
        unsafe {
            self.context.End(&query);
            self.context.Flush();
        }
        Ok(Fence { query })
    }
}

impl Fence {
    pub fn is_complete(&self, device: &mut NativeDevice) -> Result<bool> {
        let mut complete = 0u32;
        unsafe {
            device.device.GetDeviceRemovedReason()?;
            device.context.GetData(
                &self.query,
                Some(core::ptr::from_mut(&mut complete).cast()),
                4,
                d3d::D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
            )?;
        }
        Ok(complete != 0)
    }
    pub fn wait(&self, device: &mut NativeDevice, timeout: Duration) -> Result<()> {
        let start = Instant::now();
        loop {
            if self.is_complete(device)? {
                return Ok(());
            }
            if start.elapsed() >= timeout {
                return Err(Error::Timeout);
            }
            std::thread::yield_now();
        }
    }
}

impl Encoder {
    fn reset(&mut self) {
        unsafe {
            self.context.ClearState();
        }
        self.reads.clear();
        self.writes.clear();
        self.mode = Mode::None;
        self.strides.clear();
        self.index_count = None;
    }
    fn read(&mut self, key: usize) -> Result<()> {
        if self.writes.contains(&key) {
            return Err(Error::Invalid(
                "D3D11 resource is already writable in this pass".into(),
            ));
        }
        self.reads.push(key);
        Ok(())
    }
    fn write(&mut self, key: usize) -> Result<()> {
        if self.reads.contains(&key) || self.writes.contains(&key) {
            return Err(Error::Invalid(
                "D3D11 resource is already bound in this pass".into(),
            ));
        }
        self.writes.push(key);
        Ok(())
    }
    pub fn begin_compute(&mut self, pipeline: &ComputePipeline) {
        self.reset();
        unsafe {
            self.context.CSSetShader(&pipeline.raw, None);
        }
        self.mode = Mode::Compute;
    }
    pub fn begin_render(&mut self, pipeline: &RenderPipeline, target: &Texture, clear: [f32; 4]) {
        self.reset();
        self.writes.push(target.raw.as_raw() as usize);
        self.strides.clone_from(&pipeline.strides);
        unsafe {
            self.context
                .OMSetRenderTargets(Some(&[Some(target.rtv.clone())]), None);
            self.context.ClearRenderTargetView(&target.rtv, &clear);
            self.context.RSSetViewports(Some(&[d3d::D3D11_VIEWPORT {
                Width: target.width as f32,
                Height: target.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            self.context.RSSetState(&pipeline.rasterizer);
            self.context
                .IASetInputLayout(pipeline.input_layout.as_ref());
            self.context
                .IASetPrimitiveTopology(Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&pipeline.vertex, None);
            self.context.PSSetShader(&pipeline.fragment, None);
        }
        self.mode = Mode::Render;
    }
    pub fn uniform(&mut self, stage: naga::ShaderStage, slot: u32, buffer: &Buffer) -> Result<()> {
        if slot >= 14 || buffer.kind != BufferKind::Uniform {
            return Err(Error::Invalid(
                "D3D11 uniform binding out of range or wrong buffer kind".into(),
            ));
        }
        self.read(buffer.raw.as_raw() as usize)?;
        let buffers = [Some(buffer.raw.clone())];
        unsafe {
            match stage {
                naga::ShaderStage::Vertex if self.mode == Mode::Render => {
                    self.context.VSSetConstantBuffers(slot, Some(&buffers))
                }
                naga::ShaderStage::Fragment if self.mode == Mode::Render => {
                    self.context.PSSetConstantBuffers(slot, Some(&buffers))
                }
                naga::ShaderStage::Compute if self.mode == Mode::Compute => {
                    self.context.CSSetConstantBuffers(slot, Some(&buffers))
                }
                _ => {
                    return Err(Error::Invalid(
                        "D3D11 uniform stage does not match the current pass".into(),
                    ))
                }
            }
        }
        Ok(())
    }
    pub fn storage(&mut self, slot: u32, buffer: &Buffer) -> Result<()> {
        if slot >= 8 || self.mode != Mode::Compute {
            return Err(Error::Invalid(
                "D3D11 compute UAV slot out of range or no compute pass".into(),
            ));
        }
        let view = buffer
            .uav
            .as_ref()
            .ok_or_else(|| Error::Invalid("storage buffer required".into()))?;
        self.write(buffer.raw.as_raw() as usize)?;
        let views = [Some(view.clone())];
        unsafe {
            self.context
                .CSSetUnorderedAccessViews(slot, 1, Some(views.as_ptr()), None);
        }
        Ok(())
    }
    pub fn read_storage(&mut self, slot: u32, buffer: &Buffer) -> Result<()> {
        if slot >= 128 || self.mode != Mode::Compute {
            return Err(Error::Invalid(
                "D3D11 compute SRV slot out of range or no compute pass".into(),
            ));
        }
        let view = buffer
            .srv
            .as_ref()
            .ok_or_else(|| Error::Invalid("storage buffer required".into()))?;
        self.read(buffer.raw.as_raw() as usize)?;
        unsafe {
            self.context
                .CSSetShaderResources(slot, Some(&[Some(view.clone())]));
        }
        Ok(())
    }
    pub fn sampled_texture(&mut self, slot: u32, texture: &Texture) -> Result<()> {
        if slot >= 128 || self.mode != Mode::Render {
            return Err(Error::Invalid(
                "D3D11 pixel texture slot out of range or no render pass".into(),
            ));
        }
        self.read(texture.raw.as_raw() as usize)?;
        unsafe {
            self.context
                .PSSetShaderResources(slot, Some(&[Some(texture.srv.clone())]));
        }
        Ok(())
    }
    pub fn sampled_view(&mut self, slot: u32, texture: &NativeTextureView) -> Result<()> {
        if slot >= 128 || self.mode != Mode::Render {
            return Err(Error::Invalid(
                "D3D11 pixel texture slot out of range or no render pass".into(),
            ));
        }
        let view = texture
            .srv
            .as_ref()
            .ok_or_else(|| Error::Invalid("sampled texture view required".into()))?;
        self.read(texture.resource.as_raw() as usize)?;
        unsafe {
            self.context
                .PSSetShaderResources(slot, Some(&[Some(view.clone())]));
        }
        Ok(())
    }
    pub fn sampler(&mut self, slot: u32, sampler: &d3d::ID3D11SamplerState) -> Result<()> {
        if slot >= 16 || self.mode != Mode::Render {
            return Err(Error::Invalid(
                "D3D11 pixel sampler slot out of range or no render pass".into(),
            ));
        }
        unsafe {
            self.context
                .PSSetSamplers(slot, Some(&[Some(sampler.clone())]));
        }
        Ok(())
    }
    pub fn dispatch(&mut self, groups: [u32; 3]) -> Result<()> {
        if self.mode != Mode::Compute || groups.iter().any(|&n| n > 65535) {
            return Err(Error::Invalid("invalid D3D11 dispatch".into()));
        }
        unsafe {
            self.context.Dispatch(groups[0], groups[1], groups[2]);
        }
        self.dispatches += 1;
        Ok(())
    }
    pub fn vertex_buffer(&mut self, slot: u32, buffer: &Buffer, offset: u32) -> Result<()> {
        let stride = self
            .strides
            .get(slot as usize)
            .copied()
            .ok_or_else(|| Error::Invalid("vertex slot absent from pipeline".into()))?;
        if self.mode != Mode::Render
            || buffer.kind != BufferKind::Vertex
            || offset >= buffer.size
            || offset % 4 != 0
        {
            return Err(Error::Invalid("invalid D3D11 vertex buffer binding".into()));
        }
        self.read(buffer.raw.as_raw() as usize)?;
        let buffers = [Some(buffer.raw.clone())];
        unsafe {
            self.context.IASetVertexBuffers(
                slot,
                1,
                Some(buffers.as_ptr()),
                Some(&stride),
                Some(&offset),
            );
        }
        Ok(())
    }
    pub fn index_buffer(
        &mut self,
        buffer: &Buffer,
        format: wgt::IndexFormat,
        offset: u32,
    ) -> Result<()> {
        let size = match format {
            wgt::IndexFormat::Uint16 => 2,
            wgt::IndexFormat::Uint32 => 4,
        };
        if self.mode != Mode::Render
            || buffer.kind != BufferKind::Index
            || offset >= buffer.size
            || offset % size != 0
        {
            return Err(Error::Invalid("invalid D3D11 index buffer binding".into()));
        }
        self.read(buffer.raw.as_raw() as usize)?;
        unsafe {
            self.context.IASetIndexBuffer(
                &buffer.raw,
                crate::auxil::dxgi::conv::map_index_format(format),
                offset,
            );
        }
        self.index_count = Some((buffer.size - offset) / size);
        Ok(())
    }
    pub fn draw_indexed(
        &mut self,
        indices: core::ops::Range<u32>,
        base_vertex: i32,
        instances: core::ops::Range<u32>,
    ) -> Result<()> {
        if self.mode != Mode::Render
            || indices.start > indices.end
            || instances.start > instances.end
            || self.index_count.is_none_or(|n| indices.end > n)
        {
            return Err(Error::Invalid("invalid D3D11 indexed draw".into()));
        }
        unsafe {
            self.context.DrawIndexedInstanced(
                indices.end - indices.start,
                instances.end - instances.start,
                indices.start,
                base_vertex,
                instances.start,
            );
        }
        self.draw_calls += 1;
        Ok(())
    }
    pub fn draw(&mut self, vertices: u32) -> Result<()> {
        if self.mode != Mode::Render {
            return Err(Error::Invalid("D3D11 render pass required".into()));
        }
        unsafe {
            self.context.Draw(vertices, 0);
        }
        self.draw_calls += 1;
        Ok(())
    }
    pub fn copy_buffer(&mut self, source: &Buffer, target: &Buffer) -> Result<()> {
        if source.size != target.size || source.raw == target.raw {
            return Err(Error::Invalid(
                "D3D11 copies need distinct equal-sized buffers".into(),
            ));
        }
        self.reset();
        unsafe {
            self.context.CopyResource(&target.raw, &source.raw);
        }
        Ok(())
    }
    pub fn finish(self) -> Result<CommandBuffer> {
        let mut raw = None;
        unsafe {
            self.context.FinishCommandList(false, Some(&mut raw))?;
        }
        Ok(CommandBuffer {
            raw: required(raw, "command list")?,
        })
    }
}
