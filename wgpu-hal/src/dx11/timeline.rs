// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{CommandBuffer, Error, Fence, NativeDevice, Result};
use alloc::collections::VecDeque;
use core::time::Duration;
use std::time::Instant;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

pub struct TimelineFence {
    owner: ID3D11Device,
    completed: u64,
    submitted: u64,
    pending: VecDeque<(u64, Fence, CommandBuffer)>,
}

impl NativeDevice {
    pub fn timeline_fence(&self, initial_value: u64) -> TimelineFence {
        TimelineFence {
            owner: self.device.clone(),
            completed: initial_value,
            submitted: initial_value,
            pending: VecDeque::new(),
        }
    }

    pub fn submit_timeline(
        &mut self,
        commands: CommandBuffer,
        timeline: &mut TimelineFence,
        value: u64,
    ) -> Result<()> {
        timeline.check_device(self)?;
        if value <= timeline.submitted {
            return Err(Error::Invalid(
                "D3D11 fence values must increase strictly".into(),
            ));
        }
        unsafe {
            if commands.raw.GetDevice()? != self.device {
                return Err(Error::Invalid(
                    "D3D11 commands belong to a different device".into(),
                ));
            }
            self.device.GetDeviceRemovedReason()?;
            self.context.ExecuteCommandList(&commands.raw, false);
        }
        let fence = self.signal()?;
        timeline.submitted = value;
        timeline.pending.push_back((value, fence, commands));
        Ok(())
    }
}

impl TimelineFence {
    fn check_device(&self, device: &NativeDevice) -> Result<()> {
        if self.owner != device.device {
            return Err(Error::Invalid(
                "D3D11 timeline belongs to a different device".into(),
            ));
        }
        Ok(())
    }

    pub fn completed_value(&mut self, device: &mut NativeDevice) -> Result<u64> {
        self.check_device(device)?;
        while let Some((value, fence, _)) = self.pending.front() {
            if !fence.is_complete(device)? {
                break;
            }
            self.completed = *value;
            self.pending.pop_front();
        }
        Ok(self.completed)
    }

    pub fn wait(
        &mut self,
        device: &mut NativeDevice,
        value: u64,
        timeout: Option<Duration>,
    ) -> Result<bool> {
        self.check_device(device)?;
        if value > self.submitted {
            return Err(Error::Invalid(
                "D3D11 cannot wait for a value that has not been submitted".into(),
            ));
        }
        let start = Instant::now();
        loop {
            if self.completed_value(device)? >= value {
                return Ok(true);
            }
            if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                return Ok(false);
            }
            std::thread::yield_now();
        }
    }
}
