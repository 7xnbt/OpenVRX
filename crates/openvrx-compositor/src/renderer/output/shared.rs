//! Textures that a driver in this process opens on a graphics device of its
//! own.
//!
//! Drivers know them by the old kind of shared handle, a number without an
//! owner, and take turns with the compositor through the texture's keyed
//! mutex.
//!
//! The mutex alone isn't enough.  On a real graphics card a driver that had
//! taken it still read, once in some hundred pictures, what had been in its
//! textures before they were drawn to.  So a driver only hears of a picture
//! when the card has finished it, see [`Finish`].

use std::time::{Duration, Instant};

use windows::core::{Error, Interface, Result};
use windows::Win32::Foundation::{E_FAIL, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Fence, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_FENCE_FLAG_NONE,
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIKeyedMutex, IDXGIResource};

use crate::gpu::Gpu;
use crate::renderer::paint::tools::missing;
use crate::renderer::wait::Signal;

/// The key everybody uses: ALVR's driver does, and Valve's example of a
/// virtual display.
const KEY: u64 = 0;

/// A texture with a keyed mutex.  Copies of this are the same texture.
#[derive(Clone)]
pub struct Guarded {
    /// The texture: eight bits per colour, gamma-encoded.
    pub texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    name: u64,
}

impl Guarded {
    /// Allocate one.
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.ok_or_else(missing)?;
            let name = texture.cast::<IDXGIResource>()?.GetSharedHandle()?.0 as u64;
            Ok(Self { mutex: texture.cast()?, texture, name })
        }
    }

    /// Its shared handle, valid as long as the texture exists.
    pub fn name(&self) -> u64 {
        self.name
    }

    /// Take it if nobody else has it right now.
    pub fn take(&self) -> Result<bool> {
        // `AcquireSync` says with a code that isn't an error that it is
        // taken, which the wrapper would keep to itself.
        // SAFETY: plain COM call on an object that exists.
        let code = unsafe { (Interface::vtable(&self.mutex).AcquireSync)(Interface::as_raw(&self.mutex), KEY, 0) };
        match code.0 {
            0 => Ok(true),
            code if code == WAIT_TIMEOUT.0 as i32 => Ok(false),
            code if code < 0 => Err(Error::from(windows::core::HRESULT(code))),
            // The other device went away while it had the texture.
            _ => Err(Error::new(E_FAIL, "a texture was left in an unknown state")),
        }
    }

    /// Give it back.
    pub fn give(&self) -> Result<()> {
        // SAFETY: plain COM call; it fails for whoever hasn't taken it.
        unsafe { self.mutex.ReleaseSync(KEY) }
    }
}

/// Knows when the card has finished what was drawn.
pub struct Finish {
    gpu: Gpu,
    fence: ID3D11Fence,
    value: u64,
}

impl Finish {
    /// For what this device draws.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let mut fence = None;
        // SAFETY: plain COM call; the result is checked.
        unsafe { gpu.device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)? };
        Ok(Self { gpu: gpu.clone(), fence: fence.ok_or_else(missing)?, value: 0 })
    }

    /// Reaches the numbers of finished work ([`Work::number`]).
    pub fn fence(&self) -> &ID3D11Fence {
        &self.fence
    }

    /// Send everything that was drawn until now on its way to the card.
    pub fn send(&mut self) -> Result<Work> {
        self.value += 1;
        // SAFETY: plain COM calls on the context of this thread.
        unsafe {
            self.gpu.context.Signal(&self.fence, self.value)?;
            self.gpu.context.Flush();
        }
        Ok(Work { fence: self.fence.clone(), value: self.value })
    }
}

/// What was on its way to the card at some time.
pub struct Work {
    fence: ID3D11Fence,
    value: u64,
}

impl Work {
    /// More than a card that still works ever needs.
    const PATIENCE: Duration = Duration::from_secs(1);

    /// Its number.
    pub fn number(&self) -> u64 {
        self.value
    }

    /// Sleep until the card has finished it.  `false` if it doesn't, or if
    /// the device is lost.  Not for the frame loop, which never waits.
    pub fn wait(&self) -> Result<bool> {
        let finished = Signal::new()?;
        // SAFETY: plain COM call.  Windows keeps the event as long as it
        // needs it, also when this function has given up.
        unsafe { self.fence.SetEventOnCompletion(self.value, finished.handle())? };
        let start = Instant::now();
        loop {
            // SAFETY: plain COM call.
            match unsafe { self.fence.GetCompletedValue() } {
                u64::MAX => return Ok(false),
                value if value >= self.value => return Ok(true),
                _ => {}
            }
            let left = Self::PATIENCE.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(false);
            }
            finished.wait(Some(left));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{handle, AdapterChoice};

    #[test]
    fn two_devices_take_turns() {
        let choice = AdapterChoice::Software;
        let gpus = [0; 2].map(|_| Gpu::new(choice, true).expect("the software renderer works everywhere"));
        let mine = Guarded::new(&gpus[0], [16, 16]).expect("a texture");
        let mut opened: Option<ID3D11Texture2D> = None;
        // SAFETY: plain COM call with the handle of a texture that exists.
        unsafe { gpus[1].device.OpenSharedResource(handle(mine.name()), &mut opened) }.expect("the other device opens it");
        let texture = opened.expect("a texture");
        let theirs = Guarded { mutex: texture.cast().expect("it has the mutex too"), texture, name: mine.name() };
        assert!(mine.take().expect("nobody has it"));
        assert!(!theirs.take().expect("no error, only taken"));
        mine.give().expect("it was taken");
        assert!(theirs.take().expect("it is free"));
        assert!(!mine.take().expect("no error, only taken"));
        theirs.give().expect("it was taken");
        assert!(mine.take().expect("it is free"));
    }
}
