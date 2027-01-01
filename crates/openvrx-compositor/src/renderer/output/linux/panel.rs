//! The headset's own display, without a desktop in between.
//!
//! The desktop knows that it is a headset's, keeps it dark and lends it to
//! whoever asks.  Then Vulkan's driver sets the mode and shows the pictures at
//! its refreshes.  When this is dropped the desktop gets it back.

use openvrx_core::display::DisplayGeometry;
use openvrx_core::time::shared_now_ns;
use openvrx_hardware::Connector;
use openvrx_vulkan::ash::ext;
use openvrx_vulkan::DeviceFile;

use super::chain::{Chain, ChainRequest, Pace};
use super::decide::{headsets_place, ways_through_x11, Place, Plugged, Through};
use super::display::{device_file, run, Asked, Leased, Running, Taken};
use super::lease_x11::Sought;
use super::paced::{images_for, About, Paced, DEEPEST};
use super::refreshes::{FirstPixel, Refreshes};
use super::session::{Findings, Session};
use super::x11::Server;
use super::{lease_wayland, lease_x11, wayland};
use crate::gpu::{Card, Gpu, Rank};
use crate::renderer::output::{Feedback, Moment, Output, Refused, Shown};
use crate::renderer::paint::{Canvas, Painter};

/// A panel that runs.
pub struct Panel {
    headset: String,
    hz: f64,
    rates: Vec<f32>,
    // In the order in which things have to go.
    paced: Paced,
    lease: Asked,
}

fn card_file(connector: &Connector) -> Option<DeviceFile> {
    connector.card.node_number.map(|number| DeviceFile { major: number.major.into(), minor: number.minor.into() })
}

/// Which of the connected displays is the headset's.
pub fn connector_for<'a>(connectors: &'a [Connector], geometry: &DisplayGeometry) -> Option<&'a Connector> {
    let plugged: Vec<_> = connectors
        .iter()
        .map(|it| Plugged { place: Place { name: it.name.clone(), id: it.id, card: card_file(it) }, edid: it.edid, headset: it.headset })
        .collect();
    let place = headsets_place(&plugged, geometry.edid)?;
    plugged.iter().position(|it| it.place == *place).map(|index| &connectors[index])
}

/// What the kernel says about the displays.
pub fn connectors() -> Vec<Connector> {
    // Without it the desktop may still know the headset.
    openvrx_hardware::connectors().unwrap_or_else(|error| {
        tracing::debug!(%error, "Linux doesn't list the displays");
        Vec::new()
    })
}

/// The file of the card that the headset is plugged into.
pub fn card_of(geometry: &DisplayGeometry) -> Option<DeviceFile> {
    card_file(connector_for(&connectors(), geometry)?)
}

/// The panel is at another card than the one that draws.
fn wrong_card(gpu: &Gpu, headset: &str, file: DeviceFile) -> Option<Refused> {
    let drawing = gpu.device.card().display_file?;
    (drawing != file).then(|| {
        let refused = Refused::for_now(format!(
            "The {headset} is connected to another graphics card than the one OpenVRX draws with ({}). Plug it into that card.",
            gpu.name
        ));
        refused.but_on(right_card(file))
    })
}

fn right_card(file: DeviceFile) -> Option<Card> {
    crate::gpu::cards().ok()?.into_iter().find(|card| card.displays == Some(file))
}

/// A display on its way to being a panel: how it was reached, and what has it.
type Lent = (&'static str, Taken, Leased);

impl Panel {
    /// Use the headset's display if the desktop lends it.  `Ok(None)` when it
    /// doesn't; `findings` says what is known about it then.
    pub fn open_for(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry, findings: &mut Findings) -> Result<Option<Self>, Refused> {
        let connectors = connectors();
        let known = connector_for(&connectors, geometry);
        findings.session = Session::here();
        findings.any_display = !connectors.is_empty();
        findings.connector = known.map(|it| it.name.clone());
        let place = known.map(|it| Place { name: it.name.clone(), id: it.id, card: card_file(it) });
        if let Some(refused) = place.as_ref().and_then(|place| place.card).and_then(|file| wrong_card(gpu, headset, file)) {
            return Err(refused);
        }
        let size = [geometry.window.width, geometry.window.height];
        let sought = Sought { headset, edid: geometry.edid, place: place.as_ref(), size };
        let mut first = None;
        let mut lent = None;
        if findings.session.wayland {
            match Self::through_wayland(gpu, sought, findings) {
                Ok(found) => lent = found,
                Err(refused) => first = Some(refused),
            }
        }
        // Xwayland lends displays as well, in the name of the desktop.
        if lent.is_none() && findings.session.x11 {
            for way in ways_through_x11(gpu.vendor) {
                match Self::through_x11(gpu, sought, way, findings) {
                    Ok(None) => {}
                    Ok(found) => {
                        lent = found;
                        break;
                    }
                    Err(refused) => {
                        tracing::debug!(?way, "the X server's way to the headset's display fails: {}", refused.problem);
                        first.get_or_insert(refused);
                    }
                }
            }
        }
        match (lent, first) {
            (Some((through, taken, lease)), _) => Self::light_up(gpu, headset, geometry, through, taken, lease).map(Some),
            (None, Some(refused)) => Err(refused),
            (None, None) => Ok(None),
        }
    }

    fn through_wayland(gpu: &Gpu, sought: Sought<'_>, findings: &mut Findings) -> Result<Option<Lent>, Refused> {
        let Some(found) = lease_wayland::borrow(wayland::connect(), sought.headset, sought.place, &mut findings.wayland)? else {
            return Ok(None);
        };
        if let Some(refused) = device_file(&found.file).and_then(|file| wrong_card(gpu, sought.headset, file)) {
            return Err(refused);
        }
        tracing::info!(connector = found.name, "the Wayland desktop lends the headset's display");
        let taken = Taken::by_file(gpu, found.connector, found.file, found.lease.clone())?;
        Ok(Some(("Wayland", taken, found.lease)))
    }

    fn through_x11(gpu: &Gpu, sought: Sought<'_>, way: Through, findings: &mut Findings) -> Result<Option<Lent>, Refused> {
        match way {
            Through::Driver => {
                // The other way says what is missing for good.
                if super::display::needs(gpu, &[ext::acquire_xlib_display::NAME]).is_err() {
                    return Ok(None);
                }
                let Some((taken, name, lease)) = lease_x11::take_through_driver(gpu, sought)? else { return Ok(None) };
                tracing::info!(connector = name, "the graphics driver has taken over the headset's display");
                Ok(Some(("the X server and the driver", taken, lease)))
            }
            Through::Lease => {
                let server = match Server::connect() {
                    Ok(server) => server,
                    Err(why) => {
                        findings.x11 = super::session::Lends::Unreachable(format!("X11: {why}"));
                        return Ok(None);
                    }
                };
                let Some(found) = lease_x11::borrow(server, sought, &mut findings.x11)? else { return Ok(None) };
                if let Some(refused) = device_file(&found.file).and_then(|file| wrong_card(gpu, sought.headset, file)) {
                    return Err(refused);
                }
                let connector = found.connector.or_else(|| sought.place?.id).or_else(|| only_connector(&found.file));
                let Some(connector) = connector else {
                    return Err(Refused::for_now(format!(
                        "The X server lends the display of the {} without saying where it is. Update the X server or Linux.",
                        sought.headset
                    )));
                };
                tracing::info!(connector = found.name, "the X server lends the headset's display");
                let taken = Taken::by_file(gpu, connector, found.file, found.lease.clone())?;
                Ok(Some(("the X server", taken, found.lease)))
            }
        }
    }

    fn light_up(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry, through: &str, taken: Taken, lease: Leased) -> Result<Self, Refused> {
        let size = [geometry.window.width, geometry.window.height];
        let Running { surface, display, hz, rates } = run(taken, headset, size, geometry.mode_hz().into())?;
        let request = ChainRequest { size, pace: Pace::InOrder, images: images_for(gpu, false), follows: false };
        let mut chain = Chain::new(gpu, surface, request)?;
        if chain.size() != Some(size) {
            return Err(Refused::no_mode(headset, size));
        }
        // This sets the mode, for which the kernel takes its time.
        chain.begin()?;
        let about = About { name: format!("the {headset}"), refresh_ns: (1e9 / hz) as u64, through_desktop: false };
        let paced = Paced::start(gpu, chain, about, |chain| {
            // SAFETY: the display is what the chain is on.
            let fences = unsafe { FirstPixel::new(&gpu.device, display, chain) };
            fences.into_iter().map(|way| Box::new(way) as Box<dyn Refreshes>).collect()
        })?;
        tracing::info!(headset, hz, ?size, through, "drawing on the headset's own panel");
        Ok(Self { headset: headset.to_owned(), hz, rates, paced, lease: Asked::new(lease) })
    }
}

/// The connector of a lease that has just one.
fn only_connector(file: &std::os::fd::OwnedFd) -> Option<u32> {
    use std::os::fd::AsRawFd;
    /// `struct drm_mode_card_res` of Linux' `drm_mode.h`.
    #[repr(C)]
    #[derive(Default)]
    struct Resources {
        pointers: [u64; 4],
        framebuffers: u32,
        crtcs: u32,
        connectors: u32,
        encoders: u32,
        limits: [u32; 4],
    }
    /// `DRM_IOCTL_MODE_GETRESOURCES`: read and write, type `d`, number 0xA0.
    const GET_RESOURCES: u32 = 3 << 30 | (std::mem::size_of::<Resources>() as u32) << 16 | (b'd' as u32) << 8 | 0xA0;
    let mut numbers = [0u32; 1];
    let mut asked = Resources { pointers: [0, 0, numbers.as_mut_ptr() as u64, 0], connectors: 1, ..Default::default() };
    // SAFETY: the kernel writes to the structure, and one number at most to
    // where the third pointer leads; all others are counted as empty.
    let answer = unsafe { libc::ioctl(file.as_raw_fd(), GET_RESOURCES as _, &mut asked) };
    (answer == 0 && asked.connectors == 1 && numbers[0] != 0).then_some(numbers[0])
}

impl Output for Panel {
    fn name(&self) -> String {
        format!("Panel of the {}", self.headset)
    }

    fn refresh_ns(&self) -> Option<u64> {
        Some((1e9 / self.hz) as u64)
    }

    fn rates(&self) -> Vec<f32> {
        self.rates.clone()
    }

    fn deepest(&self) -> u32 {
        DEEPEST
    }

    fn rank(&self) -> Rank {
        Rank::Realtime
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused> {
        self.paced.draw(painter, canvas, moment)
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        if let Some(why) = self.lease.lost(shared_now_ns()) {
            return Err(Refused::for_now(format!(
                "The display of the {} isn't OpenVRX's any more: {why}. It is asked for again until it is back.",
                self.headset
            )));
        }
        self.paced.present(moment)
    }

    fn feedback(&mut self, _: u64) -> Option<Feedback> {
        self.paced.feedback()
    }
}

#[cfg(test)]
mod tests {
    use openvrx_hardware as hardware;

    use super::*;
    use crate::renderer::paint::tests::bench::display;

    #[test]
    fn a_file_that_is_no_card_has_no_connector() {
        assert_eq!(only_connector(&std::fs::File::open("/dev/null").expect("it is there").into()), None);
    }

    #[test]
    fn the_connector_is_that_of_the_headset() {
        let card = |minor| hardware::Card {
            name: format!("card{minor}"),
            node: format!("/dev/dri/card{minor}").into(),
            node_number: Some(hardware::DeviceNumber { major: 226, minor }),
            render_node: None,
            render_node_number: None,
            pci: None,
            driver: None,
        };
        let connector = |name: &str, product, headset, minor| Connector {
            name: name.into(),
            id: None,
            edid: openvrx_core::display::EdidId { vendor: 1, product },
            serial: 0,
            serial_text: None,
            model: None,
            headset,
            in_use: false,
            card: card(minor),
        };
        let all = [connector("DP-1", 1, false, 0), connector("DP-1", 2, true, 1)];
        let mut geometry = display();
        assert_eq!(connector_for(&all, &geometry).and_then(card_file), Some(DeviceFile { major: 226, minor: 1 }));
        geometry.edid = Some(all[0].edid);
        assert_eq!(connector_for(&all, &geometry).and_then(card_file), Some(DeviceFile { major: 226, minor: 0 }), "its driver says so");
        assert_eq!(connector_for(&all[..1], &display()), None);
    }
}
