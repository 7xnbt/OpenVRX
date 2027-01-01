//! How long the card takes for something.

use std::sync::Arc;
use std::time::Duration;

use ash::vk;

use crate::device::Device;
use crate::error::{Error, Result, Tried};

/// Time stamps that the card writes ([`crate::context::Context::stamp`]).
pub struct Clock {
    device: Arc<Device>,
    pool: vk::QueryPool,
    stamps: u32,
}

impl Clock {
    /// Room for that many stamps.  `None` when the card has no clock.
    pub fn new(device: &Arc<Device>, stamps: u32) -> Result<Option<Arc<Self>>> {
        if device.time_bits() == 0 || device.limits().timestamp_period <= 0.0 {
            return Ok(None);
        }
        let about = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(stamps);
        // SAFETY: the description outlives the call.
        let pool = device.noted(unsafe { device.raw().create_query_pool(&about, None) }).tried("making room for time stamps")?;
        Ok(Some(Arc::new(Self { device: Arc::clone(device), pool, stamps })))
    }

    /// Outside of any drawing.
    pub(crate) fn write(&self, commands: vk::CommandBuffer, stamp: u32) -> Result<()> {
        if stamp >= self.stamps {
            return Err(Error::refused(format!("there is no time stamp {stamp} of {}", self.stamps)));
        }
        let calls = self.device.raw();
        // SAFETY: the command buffer belongs to the same device, nothing is being
        // drawn, and the context keeps the clock.
        unsafe {
            calls.cmd_reset_query_pool(commands, self.pool, stamp, 1);
            calls.cmd_write_timestamp(commands, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.pool, stamp);
        }
        Ok(())
    }

    /// The time between two stamps.  Only for work that is
    /// [done](crate::context::Context::done): before that the stamps are those of
    /// the last time, or none.  `None` when they can't be read.
    pub fn between(&self, first: u32, second: u32) -> Option<Duration> {
        let read = |stamp: u32| {
            if stamp >= self.stamps {
                return None;
            }
            let mut value = [0u64];
            // SAFETY: there is room for one number.
            let result = unsafe { self.device.raw().get_query_pool_results(self.pool, stamp, &mut value, vk::QueryResultFlags::TYPE_64) };
            self.device.noted(result).is_ok().then_some(value[0])
        };
        Some(elapsed(read(first)?, read(second)?, self.device.time_bits(), self.device.limits().timestamp_period))
    }
}

/// The clock begins again at 0 when its bits are full.
fn elapsed(first: u64, second: u64, bits: u32, nanoseconds: f32) -> Duration {
    let ticks = second.wrapping_sub(first) & (u64::MAX >> (64 - bits.clamp(1, 64)));
    Duration::from_nanos((ticks as f64 * f64::from(nanoseconds)) as u64)
}

impl Drop for Clock {
    fn drop(&mut self) {
        // SAFETY: the work of the card holds on to it.
        unsafe { self.device.raw().destroy_query_pool(self.pool, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_may_begin_again() {
        assert_eq!(elapsed(100, 300, 64, 10.0), Duration::from_nanos(2000));
        assert_eq!(elapsed((1 << 36) - 50, 50, 36, 1.0), Duration::from_nanos(100));
    }
}
