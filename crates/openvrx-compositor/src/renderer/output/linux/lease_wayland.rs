//! Borrowing the headset's display from a Wayland desktop
//! (`wp_drm_lease_device_v1`).
//!
//! The desktop has one such object for every graphics card.  It lists the
//! displays that it keeps out of the desktop, and lends one as a file of the
//! kernel.

use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::drm_lease::v1::client::wp_drm_lease_connector_v1::{self, WpDrmLeaseConnectorV1};
use wayland_protocols::wp::drm_lease::v1::client::wp_drm_lease_device_v1::{self, WpDrmLeaseDeviceV1};
use wayland_protocols::wp::drm_lease::v1::client::wp_drm_lease_request_v1::WpDrmLeaseRequestV1;
use wayland_protocols::wp::drm_lease::v1::client::wp_drm_lease_v1::{self, WpDrmLeaseV1};

use super::decide::{headsets_offer, Offer, Place};
use super::display::{device_file, Lease, Leased};
use super::session::Lends;
use super::wayland::dispatch_until;
use crate::renderer::output::Refused;

/// How long the desktop may take to answer.
const ANSWER: Duration = Duration::from_secs(5);
/// How long it may take to lend the display: it may ask the user first.
const PERMISSION: Duration = Duration::from_secs(30);

/// A graphics card of the desktop.
struct Desk {
    global: u32,
    proxy: WpDrmLeaseDeviceV1,
    /// Tells which card it is.
    file: Option<OwnedFd>,
    /// Everything it has to lend is listed.
    done: bool,
}

/// A display it lends.
struct Lent {
    desk: ObjectId,
    proxy: WpDrmLeaseConnectorV1,
    offer: Offer,
    withdrawn: bool,
}

#[derive(Default)]
struct State {
    listed: bool,
    desks: Vec<Desk>,
    lent: Vec<Lent>,
    /// What was asked for.
    file: Option<OwnedFd>,
    finished: bool,
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(state: &mut Self, registry: &WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
        match event {
            wl_registry::Event::Global { name, interface, .. } if interface == WpDrmLeaseDeviceV1::interface().name => {
                let proxy = registry.bind(name, 1, queue, ());
                state.desks.push(Desk { global: name, proxy, file: None, done: false });
            }
            wl_registry::Event::GlobalRemove { name } => state.desks.retain(|desk| desk.global != name),
            _ => {}
        }
    }
}

impl Dispatch<wayland_client::protocol::wl_callback::WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &wayland_client::protocol::wl_callback::WlCallback,
        _: wayland_client::protocol::wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.listed = true;
    }
}

impl Dispatch<WpDrmLeaseDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &WpDrmLeaseDeviceV1,
        event: wp_drm_lease_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_drm_lease_device_v1::Event;
        let Some(desk) = state.desks.iter_mut().find(|desk| desk.proxy == *proxy) else { return };
        match event {
            Event::DrmFd { fd } => {
                let card = device_file(&fd);
                desk.file = Some(fd);
                for lent in state.lent.iter_mut().filter(|lent| lent.desk == proxy.id()) {
                    lent.offer.card = card;
                }
            }
            Event::Connector { id } => {
                let card = desk.file.as_ref().and_then(device_file);
                state.lent.push(Lent { desk: proxy.id(), proxy: id, offer: Offer { card, ..Default::default() }, withdrawn: false });
            }
            Event::Done => desk.done = true,
            _ => {}
        }
    }

    event_created_child!(State, WpDrmLeaseDeviceV1, [
        wp_drm_lease_device_v1::EVT_CONNECTOR_OPCODE => (WpDrmLeaseConnectorV1, ()),
    ]);
}

impl Dispatch<WpDrmLeaseConnectorV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &WpDrmLeaseConnectorV1,
        event: wp_drm_lease_connector_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_drm_lease_connector_v1::Event;
        let Some(lent) = state.lent.iter_mut().find(|lent| lent.proxy == *proxy) else { return };
        match event {
            Event::Name { name } => lent.offer.name = name,
            Event::ConnectorId { connector_id } => lent.offer.id = Some(connector_id),
            Event::Withdrawn => lent.withdrawn = true,
            // The description can have a serial number in it.
            _ => {}
        }
    }
}

impl Dispatch<WpDrmLeaseRequestV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpDrmLeaseRequestV1,
        _: <WpDrmLeaseRequestV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpDrmLeaseV1, ()> for State {
    fn event(state: &mut Self, _: &WpDrmLeaseV1, event: wp_drm_lease_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wp_drm_lease_v1::Event::LeaseFd { leased_fd } => state.file = Some(leased_fd),
            wp_drm_lease_v1::Event::Finished => state.finished = true,
            _ => {}
        }
    }
}

/// A display lent by the desktop.
pub struct Borrowed {
    /// The kernel's number for the connector.
    pub connector: u32,
    pub name: String,
    pub file: OwnedFd,
    pub lease: Leased,
}

struct WaylandLease {
    state: State,
    queue: EventQueue<State>,
    lease: WpDrmLeaseV1,
    connection: Connection,
}

impl Lease for WaylandLease {
    fn lost(&mut self) -> Option<String> {
        let over = |state: &State| state.finished;
        match dispatch_until(&mut self.queue, &mut self.state, Duration::ZERO, over) {
            Ok(false) => None,
            Ok(true) => Some("the desktop has taken it back".into()),
            Err(error) => Some(format!("the desktop has gone: {error}")),
        }
    }
}

impl Drop for WaylandLease {
    fn drop(&mut self) {
        self.lease.destroy();
        for lent in &self.state.lent {
            lent.proxy.destroy();
        }
        for desk in &self.state.desks {
            desk.proxy.release();
        }
        if let Err(error) = self.connection.flush() {
            // Closing the connection ends the lease as well.
            tracing::debug!(%error, "the desktop wasn't told that the headset's display is free");
        }
    }
}

/// What the desktop has to lend.
struct Shop {
    state: State,
    queue: EventQueue<State>,
    connection: Connection,
}

impl Shop {
    fn enter(connection: Connection) -> Result<Self, String> {
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        let display = connection.display();
        display.get_registry(&handle, ());
        display.sync(&handle, ());
        let mut state = State::default();
        let complete = |state: &State| state.listed && state.desks.iter().all(|desk| desk.done);
        match dispatch_until(&mut queue, &mut state, ANSWER, complete) {
            Err(error) => Err(error.to_string()),
            // One card that doesn't answer is no reason to leave the others out.
            Ok(false) if !state.listed => Err("it doesn't answer".into()),
            Ok(_) => Ok(Self { state, queue, connection }),
        }
    }

    fn lends(&self) -> Lends {
        if self.state.desks.is_empty() {
            Lends::Never
        } else if self.state.lent.iter().all(|lent| lent.withdrawn) {
            Lends::Nothing
        } else {
            Lends::Others
        }
    }

    /// Borrow the headset's display.  `Ok(None)` when it isn't among what the
    /// desktop lends.
    fn borrow(mut self, headset: &str, place: Option<&Place>) -> Result<Option<Borrowed>, Refused> {
        self.state.lent.retain(|lent| !lent.withdrawn);
        let offers: Vec<_> = self.state.lent.iter().map(|lent| lent.offer.clone()).collect();
        tracing::debug!(?offers, ?place, "displays that the Wayland desktop lends");
        let Some(chosen) = headsets_offer(&offers, place) else { return Ok(None) };
        let lent = &self.state.lent[chosen];
        let Some(desk) = self.state.desks.iter().find(|desk| desk.proxy.id() == lent.desk) else { return Ok(None) };
        let Some(connector) = lent.offer.id else {
            let problem = format!("The desktop lends the display of the {headset} without saying where it is. Update the desktop.");
            return Err(Refused::for_now(problem));
        };
        let handle = self.queue.handle();
        let request = desk.proxy.create_lease_request(&handle, ());
        request.request_connector(&lent.proxy);
        let lease = request.submit(&handle, ());
        let answered = |state: &State| state.file.is_some() || state.finished;
        let answer = dispatch_until(&mut self.queue, &mut self.state, PERMISSION, answered);
        let file = self.state.file.take().filter(|_| !self.state.finished);
        // From here on dropping it tells the desktop.
        let Self { state, queue, connection } = self;
        let lease = WaylandLease { state, queue, lease, connection };
        if let Err(error) = answer {
            return Err(Refused::for_now(format!("The desktop has gone while it was asked for the display of the {headset}: {error}")));
        }
        let Some(file) = file else {
            return Err(Refused::for_now(format!(
                "The desktop doesn't lend the display of the {headset}. Another program may have it: close SteamVR, Monado and everything \
                 else for headsets. If the desktop has asked for permission, allow it."
            )));
        };
        Ok(Some(Borrowed { connector, name: offers[chosen].name.clone(), file, lease: Arc::new(Mutex::new(lease)) }))
    }
}

/// Borrow the headset's display through this connection.  `Ok(None)` when it
/// doesn't lend it; `lends` says why.
pub fn borrow(
    connection: Result<Connection, String>,
    headset: &str,
    place: Option<&Place>,
    lends: &mut Lends,
) -> Result<Option<Borrowed>, Refused> {
    let shop = match connection.and_then(Shop::enter) {
        Ok(shop) => shop,
        Err(why) => {
            *lends = Lends::Unreachable(format!("Wayland: {why}"));
            return Ok(None);
        }
    };
    *lends = shop.lends();
    shop.borrow(headset, place)
}

/// The names of the displays that the desktop lends, and what it says about
/// lending.
pub fn offers(connection: Result<Connection, String>) -> (Lends, Vec<Offer>) {
    match connection.and_then(Shop::enter) {
        Ok(shop) => (shop.lends(), shop.state.lent.iter().filter(|lent| !lent.withdrawn).map(|lent| lent.offer.clone()).collect()),
        Err(why) => (Lends::Unreachable(format!("Wayland: {why}")), Vec::new()),
    }
}

#[cfg(test)]
#[path = "lease_wayland/tests.rs"]
mod tests;
