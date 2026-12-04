//! Experimental native D3D11 building blocks.
//!
//! Not registered as a HAL Api until resource, command and synchronization
//! contracts are implemented. No ANGLE or DX12 fallback.
//!
//! Historical reference: gfx-rs/wgpu at
//! 12869e36fedec1bcea60a025795bb511f9967852, wgpu-hal/src/dx11/library.rs.
//! Uses the current workspace's windows bindings rather than legacy winapi.

mod command;
mod resource;
mod shader;
mod surface;
mod texture;
mod timeline;

pub use command::{CommandBuffer, Encoder, Fence};
pub use resource::{Buffer, BufferKind, Texture};
pub use shader::{
    compile_naga, compile_wgsl, BindingClass, BindingSlot, ComputePipeline, RenderPipeline, Shader,
};
pub use surface::Swapchain;
pub use texture::{NativeTexture, NativeTextureView, TextureCapabilities};
pub use timeline::TimelineFence;

use alloc::{format, string::String};

#[derive(Debug)]
pub enum Error {
    Windows(windows::core::Error),
    Invalid(String),
    Timeout,
}

impl From<windows::core::Error> for Error {
    fn from(error: windows::core::Error) -> Self {
        Self::Windows(error)
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Windows(e) => write!(f, "D3D11: {e}"),
            Self::Invalid(e) => f.write_str(e),
            Self::Timeout => f.write_str("D3D11 GPU completion timed out"),
        }
    }
}
impl core::error::Error for Error {}
pub type Result<T> = core::result::Result<T, Error>;
pub(super) fn required<T>(value: Option<T>, stage: &str) -> Result<T> {
    value.ok_or_else(|| Error::Invalid(format!("D3D11 returned no {stage}")))
}

use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{Direct3D, Direct3D11, Dxgi},
};

/// Enumerate physical DXGI adapters without silently selecting WARP.
/// Device creation is deliberately separate: an adapter may lack FL11_0.
pub fn hardware_adapters() -> windows::core::Result<alloc::vec::Vec<Dxgi::IDXGIAdapter1>> {
    use windows::core::Interface as _;
    let factory: Dxgi::IDXGIFactory1 = unsafe { Dxgi::CreateDXGIFactory1()? };
    let mut adapters = alloc::vec::Vec::new();
    for index in 0..u32::MAX {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == Dxgi::DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error),
        };
        let desc = unsafe { adapter.GetDesc1()? };
        if desc.Flags & Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
            // Validate that the adapter exposes the base interface used by D3D11.
            let _: Dxgi::IDXGIAdapter = adapter.cast()?;
            adapters.push(adapter);
        }
    }
    Ok(adapters)
}

/// Native device and its immediate context. Consumers must serialize context
/// access; this is not yet a wgpu HAL Device or Queue.
pub struct NativeDevice {
    pub device: Direct3D11::ID3D11Device,
    pub context: Direct3D11::ID3D11DeviceContext,
    pub feature_level: Direct3D::D3D_FEATURE_LEVEL,
}

/// Create a device for a specific DXGI adapter, or the default hardware adapter.
/// Does not fall back to software.
pub fn open_hardware(adapter: Option<&Dxgi::IDXGIAdapter>) -> windows::core::Result<NativeDevice> {
    let driver = if adapter.is_some() {
        Direct3D::D3D_DRIVER_TYPE_UNKNOWN
    } else {
        Direct3D::D3D_DRIVER_TYPE_HARDWARE
    };
    open(adapter, driver)
}

/// Explicit software device for native D3D11 conformance tests only.
pub fn open_warp() -> windows::core::Result<NativeDevice> {
    open(None, Direct3D::D3D_DRIVER_TYPE_WARP)
}

fn open(
    adapter: Option<&Dxgi::IDXGIAdapter>,
    driver: Direct3D::D3D_DRIVER_TYPE,
) -> windows::core::Result<NativeDevice> {
    let mut device = None;
    let mut context = None;
    let mut feature_level = Direct3D::D3D_FEATURE_LEVEL::default();
    // Start with FL11_0 to avoid older runtimes rejecting an FL11_1 request.
    let levels = [Direct3D::D3D_FEATURE_LEVEL_11_0];
    // SAFETY: output pointers refer to initialized local storage, and the
    // feature-level slice and optional adapter live throughout the call.
    unsafe {
        Direct3D11::D3D11CreateDevice(
            adapter,
            driver,
            HMODULE::default(),
            Direct3D11::D3D11_CREATE_DEVICE_FLAG(0),
            Some(&levels),
            Direct3D11::D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut feature_level),
            Some(&mut context),
        )?;
    }
    let missing = || windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL);
    Ok(NativeDevice {
        device: device.ok_or_else(missing)?,
        context: context.ok_or_else(missing)?,
        feature_level,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires Windows D3D11 WARP runtime"]
    fn native_warp_device() {
        let device = super::open_warp().expect("D3D11 WARP device");
        assert_eq!(
            device.feature_level,
            super::Direct3D::D3D_FEATURE_LEVEL_11_0
        );
        // SAFETY: querying the status of a live COM device.
        unsafe { device.device.GetDeviceRemovedReason() }.expect("device healthy");
    }
}

#[cfg(test)]
mod tests_native;
