//! Single inputs that the scene application doesn't get, because the
//! dashboard uses them for something in the world.
//!
//! What is taken is written down in one place only, the shared memory
//! ([`openvrx_ipc::shared::DeviceBlock::taken`]).  Programs look there for
//! themselves whenever they read their input, so nothing else about them
//! changes: they keep the user's attention, their other inputs and their
//! controllers' poses.

use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppErrorCode, AppResponse};

use super::{refuse, Answer, Inner, SessionManager};
use crate::lock;

impl SessionManager {
    /// Take exactly these inputs from the scene application: device indices,
    /// and a bit for each component.
    pub(super) fn take_inputs(&self, client: &ClientIdentity, taken: &[(u32, u64)]) -> Answer {
        self.only_ours(client)?;
        let mut inner = lock(&self.inner);
        if inner.dashboard_open {
            if taken.iter().all(|(_, components)| *components == 0) {
                // Everything goes back by itself, in the right moment.
                return Ok(AppResponse::Done);
            }
            // It would last until after the dashboard is closed, when nobody
            // needs it any more.
            return Err(refuse(AppErrorCode::NotAllowed, "the dashboard is open, and no application gets any input meanwhile"));
        }
        let missing = self.publisher.take_inputs(taken);
        let any = taken.iter().any(|(device, components)| *components != 0 && !missing.contains(device));
        inner.inputs_taken_by = any.then_some(client.connection);
        match missing.as_slice() {
            [] => Ok(AppResponse::Done),
            missing => Err(refuse(AppErrorCode::NotFound, format!("there are no devices {missing:?} to take inputs of; the others' are taken"))),
        }
    }

    /// Give the scene application everything back.
    pub(super) fn give_inputs_back(&self, inner: &mut Inner) {
        if inner.inputs_taken_by.take().is_some() {
            self.publisher.take_inputs(&[]);
        }
    }

    /// A program is gone, perhaps without having given back what it took.
    pub(super) fn give_back_inputs_of(&self, connection: u64) {
        let mut inner = lock(&self.inner);
        if inner.inputs_taken_by == Some(connection) {
            self.give_inputs_back(&mut inner);
        }
    }
}
