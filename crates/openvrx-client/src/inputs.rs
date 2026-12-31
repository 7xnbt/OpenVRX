//! What a program hears of a device's buttons and axes.
//!
//! The dashboard may take single inputs from the scene application
//! ([`DeviceBlock::taken`]): a trigger that clicks on a screen in the room
//! must not fire in the game as well.  OpenVR and OpenXR both read
//! components through [`Inputs`] and nowhere else, so none of their many
//! ways to a button can forget about that.

use std::sync::atomic::Ordering;

use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{component_bit, DeviceBlock};

/// What a component says at the moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Input {
    /// The number; 0 and 1 for no and yes.
    pub value: f32,
    /// The driver has supplied a value.
    pub active: bool,
    /// When it last changed, on the shared clock; 0 when unknown.
    pub changed_ns: u64,
}

/// The components of a device as one program is to see them.  Made anew each
/// time the program reads its input.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    block: &'a DeviceBlock,
    /// The components that are at rest whatever the user does, a bit for
    /// each.
    withheld: u64,
}

impl<'a> Inputs<'a> {
    /// For a program of this kind.  Only a scene application is kept from
    /// anything.
    pub fn new(block: &'a DeviceBlock, kind: AppKind) -> Self {
        let withheld = if kind == AppKind::Scene { block.taken.load(Ordering::Relaxed) } else { 0 };
        Self { block, withheld }
    }

    /// Everything as it is, for what isn't an input: how far the fingers of a
    /// hand are bent.
    pub fn whole(block: &'a DeviceBlock) -> Self {
        Self { block, withheld: 0 }
    }

    /// The device they are of.
    pub fn block(&self) -> &'a DeviceBlock {
        self.block
    }

    /// What a component says; `None` for one that isn't shared.
    pub fn get(&self, component: usize) -> Option<Input> {
        let cell = self.block.components.get(component)?;
        let active = cell.active.load(Ordering::Acquire) != 0;
        if self.withheld & component_bit(component) != 0 {
            // Not when it changed either: that would give away that the user
            // does something with it.
            return Some(Input { value: 0.0, active, changed_ns: 0 });
        }
        let value = f32::from_bits(cell.value.load(Ordering::Acquire));
        Some(Input { value, active, changed_ns: cell.changed_ns.load(Ordering::Acquire) })
    }
}

#[cfg(test)]
mod tests {
    use openvrx_ipc::shared::MAX_COMPONENTS;

    use super::*;

    #[test]
    fn only_a_game_is_kept_from_what_the_dashboard_took() {
        // SAFETY: the block consists of atomic numbers and arrays of plain
        // ones, for which zeros are valid.
        let block: Box<DeviceBlock> = unsafe { Box::new_zeroed().assume_init() };
        for (component, cell) in block.components.iter().enumerate().take(3) {
            cell.value.store((1.0 + component as f32).to_bits(), Ordering::Release);
            cell.active.store(1, Ordering::Release);
            cell.changed_ns.store(100, Ordering::Release);
        }
        block.taken.store(component_bit(1) | component_bit(MAX_COMPONENTS - 1), Ordering::Release);
        let (said, at_rest) = (|value| Some(Input { value, active: true, changed_ns: 100 }), Some(Input { value: 0.0, active: true, changed_ns: 0 }));
        let seen = |inputs: Inputs| [0, 1, 2].map(|component| inputs.get(component));
        assert_eq!(seen(Inputs::new(&block, AppKind::Scene)), [said(1.0), at_rest, said(3.0)]);
        for kind in [AppKind::Overlay, AppKind::Background, AppKind::Utility] {
            assert_eq!(seen(Inputs::new(&block, kind)), [said(1.0), said(2.0), said(3.0)], "{kind:?}");
        }
        assert_eq!(seen(Inputs::whole(&block)), [said(1.0), said(2.0), said(3.0)]);
        // One the driver has said nothing about stays that way.
        assert_eq!(Inputs::new(&block, AppKind::Scene).get(MAX_COMPONENTS - 1), Some(Input::default()));
        assert_eq!(Inputs::new(&block, AppKind::Scene).get(MAX_COMPONENTS), None);
        block.taken.store(0, Ordering::Release);
        assert_eq!(seen(Inputs::new(&block, AppKind::Scene)), [said(1.0), said(2.0), said(3.0)], "given back");
    }
}
