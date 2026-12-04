// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{Error, NativeDevice, Result, Texture};
use windows::{
    core::Interface,
    Win32::{
        Foundation::HWND,
        Graphics::Dxgi::{self, Common as dxgi},
    },
};

pub struct Swapchain {
    raw: Dxgi::IDXGISwapChain1,
    width: u32,
    height: u32,
}

impl NativeDevice {
    /// # Safety
    /// The HWND must be live, belong to this process and outlive the swapchain.
    pub unsafe fn swapchain(&self, window: HWND, width: u32, height: u32) -> Result<Swapchain> {
        if width == 0 || height == 0 {
            return Err(Error::Invalid("zero-sized swapchain".into()));
        }
        let device: Dxgi::IDXGIDevice = self.device.cast()?;
        let adapter = unsafe { device.GetAdapter()? };
        let factory: Dxgi::IDXGIFactory2 = unsafe { adapter.GetParent()? };
        let desc = Dxgi::DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: dxgi::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: dxgi::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: Dxgi::DXGI_USAGE_RENDER_TARGET_OUTPUT | Dxgi::DXGI_USAGE_SHADER_INPUT,
            BufferCount: 2,
            SwapEffect: Dxgi::DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            Scaling: Dxgi::DXGI_SCALING_STRETCH,
            AlphaMode: dxgi::DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        let raw =
            unsafe { factory.CreateSwapChainForHwnd(&self.device, window, &desc, None, None)? };
        Ok(Swapchain { raw, width, height })
    }
}

impl Swapchain {
    pub fn target(&self, device: &NativeDevice) -> Result<Texture> {
        let raw = unsafe { self.raw.GetBuffer(0)? };
        device.wrap_target(raw, self.width, self.height)
    }
    /// Returns false when the window is occluded; that is not a presented frame.
    pub fn present(&mut self, device: &mut NativeDevice, vsync: bool) -> Result<bool> {
        unsafe {
            device.device.GetDeviceRemovedReason()?;
        }
        let result = unsafe { self.raw.Present(u32::from(vsync), Dxgi::DXGI_PRESENT(0)) };
        if result == windows::Win32::Foundation::DXGI_STATUS_OCCLUDED {
            return Ok(false);
        }
        result.ok()?;
        Ok(true)
    }
    /// All previously acquired targets must be dropped before resizing.
    pub fn resize(&mut self, device: &mut NativeDevice, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 {
            return Err(Error::Invalid("zero-sized swapchain".into()));
        }
        unsafe {
            device.context.ClearState();
            device.context.Flush();
        }
        unsafe {
            self.raw.ResizeBuffers(
                2,
                width,
                height,
                dxgi::DXGI_FORMAT_R8G8B8A8_UNORM,
                Dxgi::DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }
}
