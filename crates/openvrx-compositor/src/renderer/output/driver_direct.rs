//! Pictures for drivers that show them themselves
//! (`IVRDriverDirectModeComponent`): ALVR, Steam Link and others that send
//! them to a headset of their own.
//!
//! The driver allocates three textures for each eye and says which one comes
//! next.  The finished eye images are copied there as they are, or in the
//! user's colours if there are any: the headset at the other end corrects them
//! for its lenses.  The driver hears of them when
//! the graphics card has finished the copies, and a texture with a keyed
//! mutex, which is taken while the compositor draws and while the driver
//! reads, keeps the next ones off.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use openvrx_core::display::{DriverDirectMode, DriverLayerEye, Fov, HeadsetDisplay, SwapTextureDesc, SwapTextureSet};
use openvrx_core::time::{shared_now_ns, SystemClock};
use openvrx_ipc::formats::RGBA8_SRGB;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB};

use super::errands::{Errands, Runners, STUCK_NS};
use super::queue::Stopwatch;
use super::shared::{Finish, Guarded, Work};
use super::{Feedback, Moment, Output, Refused, Shown, Wanted};
use crate::gpu::{self, handle, AdapterChoice, Card, Gpu};
use crate::renderer::paint::targets::Image;
use crate::renderer::paint::{Canvas, Painter, FAR, NEAR};

/// Time a driver gets to make its textures.
const PATIENCE: Duration = Duration::from_secs(3);
/// `PostPresent` has waited for a refresh if it took longer than this.
const LEAST_WAIT_NS: u64 = 1_000_000;
/// A driver that has reported a refresh within this time reports them all.
const SILENCE_NS: u64 = 1_000_000_000;
/// `VRSwapTextureFlag_Shared_NTHandle`
const NT_HANDLES: u32 = 1;

/// What the driver has said.
enum Answer {
    /// Its textures, and which one of each eye to draw to first.
    Textures(Loan, [u32; 2]),
    /// It doesn't make any.
    Nothing,
    /// It has taken a picture.
    Taken {
        /// Which textures to draw to next.
        next: [u32; 2],
        /// The refresh the picture was meant for.
        planned_ns: u64,
        /// When it came back from waiting for the next refresh.
        vsync_ns: Option<u64>,
        /// It says that a picture was late or left out.
        late: bool,
    },
}

/// Textures the driver has made for both eyes.  It gets them back when this
/// is dropped.
struct Loan {
    driver: Arc<dyn DriverDirectMode>,
    errands: Errands,
    sets: [SwapTextureSet; 2],
}

impl Loan {
    /// One handle names the whole set.
    fn names(&self) -> [u64; 2] {
        self.sets.map(|set| set.handles[0])
    }
}

impl Drop for Loan {
    fn drop(&mut self) {
        let (driver, names) = (Arc::clone(&self.driver), self.names());
        self.errands.leave(move || names.into_iter().for_each(|name| driver.destroy_textures(name)));
    }
}

/// A picture on its way to the driver.
struct Delivery {
    driver: Arc<dyn DriverDirectMode>,
    names: [u64; 2],
    /// Which textures it is in.
    places: [u32; 2],
    eyes: [DriverLayerEye; 2],
    moment: Moment,
    /// Keeps the two devices apart; has to exist until the driver is done.
    guard: Guarded,
    answers: Sender<Answer>,
}

/// The driver.
pub struct DriverDirect {
    headset: String,
    display: Arc<dyn HeadsetDisplay>,
    clock: SystemClock,
    gpu: Gpu,
    size: [u32; 2],
    errands: Errands,
    /// The driver's textures, as this device sees them.
    textures: [Vec<ID3D11Texture2D>; 2],
    /// An eye image in the user's colours, while there are any.  Not every driver
    /// makes textures that can be drawn to, so this is copied like the others;
    /// it costs one more pass over the image for each eye.
    graded: Option<Image>,
    // After the textures, so that nobody has one open when it goes.
    loan: Loan,
    guard: Guarded,
    finish: Finish,
    stopwatch: Stopwatch,
    /// For the driver's thread.
    sender: Sender<Answer>,
    answers: Receiver<Answer>,
    /// Which textures are drawn to next; `None` while the driver has the
    /// last picture.
    next: Option<[u32; 2]>,
    /// Drawn, but not handed over yet.
    drawn: Option<Delivery>,
    handed_ns: u64,
    /// The last refresh the driver has reported, and the time between two.
    reported_ns: u64,
    period_ns: u64,
    feedback: Feedback,
}

fn address(driver: &Arc<dyn DriverDirectMode>) -> usize {
    Arc::as_ptr(driver).cast::<()>() as usize
}

/// Ask the driver for textures.  Runs on its thread.
fn borrow_textures(driver: Arc<dyn DriverDirectMode>, errands: Errands, size: [u32; 2], answers: &Sender<Answer>) {
    let desc = SwapTextureDesc { width: size[0], height: size[1], format: RGBA8_SRGB, sample_count: 1 };
    let own = std::process::id();
    let answer = match driver.create_textures(own, desc) {
        None => Answer::Nothing,
        Some(left) => match driver.create_textures(own, desc) {
            None => {
                driver.destroy_textures(left.handles[0]);
                Answer::Nothing
            }
            Some(right) => {
                let loan = Loan { driver, errands, sets: [left, right] };
                let next = loan.driver.next_texture(loan.names());
                Answer::Textures(loan, next)
            }
        },
    };
    // Whoever has given up waiting gives the textures back by not taking
    // them.
    let _ = answers.send(answer);
}

/// Give the driver a picture as soon as the card has drawn it, and wait with it
/// for the next refresh.  Runs on its thread.
fn hand_over(delivery: Delivery, work: &Work) {
    let Delivery { driver, names, places, mut eyes, moment, guard, answers } = delivery;
    if !matches!(work.wait(), Ok(true)) {
        // Better none than one that isn't finished.  A lost device is
        // noticed elsewhere.  If nobody listens, the output was closed.
        let _ = answers.send(Answer::Taken { next: places, planned_ns: moment.vsync.time_ns, vsync_ns: None, late: true });
        return;
    }
    let ahead = moment.lights_up_ns.saturating_sub(shared_now_ns()) as f32 / 1e9;
    eyes.iter_mut().for_each(|eye| eye.prediction_secs = ahead);
    driver.submit_layer(eyes);
    driver.present(guard.name());
    let before_ns = shared_now_ns();
    driver.post_present(0, 0);
    let after_ns = shared_now_ns();
    let timing = driver.frame_timing();
    let next = driver.next_texture(names);
    // Nobody listens any more when the output was closed meanwhile.
    let _ = answers.send(Answer::Taken {
        next,
        planned_ns: moment.vsync.time_ns,
        vsync_ns: (after_ns.saturating_sub(before_ns) >= LEAST_WAIT_NS).then_some(after_ns),
        late: timing.mispresented > 0 || timing.dropped > 0,
    });
}

/// Open a texture of the driver.
fn open_texture(gpu: &Gpu, set: &SwapTextureSet, name: u64, size: [u32; 2]) -> Result<ID3D11Texture2D, String> {
    // SAFETY: plain COM calls whose results are checked; a handle that isn't
    // one is refused.
    let (texture, desc) = unsafe {
        let texture: ID3D11Texture2D = if set.flags & NT_HANDLES != 0 {
            gpu.device.OpenSharedResource1(handle(name)).map_err(|e| e.to_string())?
        } else {
            let mut texture = None;
            gpu.device.OpenSharedResource(handle(name), &mut texture).map_err(|e| e.to_string())?;
            texture.ok_or("there is no texture behind it")?
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        (texture, desc)
    };
    let family = [DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB];
    let fits = [desc.Width, desc.Height] == size && desc.MipLevels == 1 && desc.ArraySize == 1 && desc.SampleDesc.Count == 1;
    if fits && family.contains(&desc.Format) {
        Ok(texture)
    } else {
        Err(format!("they have {}x{} pixels of format {}", desc.Width, desc.Height, desc.Format.0))
    }
}

/// The graphics card that can open a driver's textures when that of `gpu`
/// can't.  A texture can only be opened on the card it was made on, and drivers
/// often take the first one Windows lists: in a laptop that can be the
/// processor's graphics, while the compositor starts on the fastest card.
fn card_of(gpu: &Gpu, set: &SwapTextureSet, size: [u32; 2]) -> Option<Card> {
    let cards = gpu::cards().inspect_err(|e| tracing::debug!("Windows doesn't list the graphics cards: {e}")).ok()?;
    cards.into_iter().filter(|card| card.luid != gpu.luid).find(|card| opens_on(card, set, size))
}

/// The driver works on the entry of this card that stands for made-up monitors
/// ([`Card::made_up`]).  Its textures can be opened on the card itself then, but
/// it can't open those of the compositor.
pub(super) fn on_made_up_twin(gpu: &Gpu, set: &SwapTextureSet, size: [u32; 2]) -> Option<Card> {
    let cards = gpu::cards().inspect_err(|e| tracing::debug!("Windows doesn't list the graphics cards: {e}")).ok()?;
    cards.into_iter().filter(|card| card.made_up && card.luid != gpu.luid && card.name == gpu.name).find(|card| opens_on(card, set, size))
}

/// The driver's textures can be opened on this card.
fn opens_on(card: &Card, set: &SwapTextureSet, size: [u32; 2]) -> bool {
    Gpu::new(AdapterChoice::Luid(card.luid), false).is_ok_and(|gpu| open_texture(&gpu, set, set.handles[0], size).is_ok())
}

/// A projection the way OpenVR writes it, row by row.
fn rows(fov: Fov) -> [[f32; 4]; 4] {
    fov.projection(NEAR, FAR).transpose().to_cols_array_2d()
}

impl DriverDirect {
    /// Borrow textures from a driver for a headset.
    pub fn open(gpu: &Gpu, wanted: &Wanted, driver: &Arc<dyn DriverDirectMode>, runners: &mut Runners) -> Result<Self, Refused> {
        let (headset, size) = (&wanted.headset, wanted.geometry.recommended_size);
        let silent = || Refused::silent(headset);
        let no_thread = |e: std::io::Error| Refused::for_now(format!("Windows has no thread left for the driver of the {headset}: {e}"));
        let errands = runners.working_for(address(driver)).map_err(no_thread)?.ok_or_else(silent)?;
        let (sender, answers) = channel();
        errands.leave({
            let (driver, errands, sender) = (Arc::clone(driver), errands.clone(), sender.clone());
            move || borrow_textures(driver, errands, size, &sender)
        });
        let (loan, next) = match answers.recv_timeout(PATIENCE) {
            Ok(Answer::Textures(loan, next)) => (loan, next),
            Ok(_) => {
                let [width, height] = size;
                return Err(Refused::for_now(format!("The driver of the {headset} has no textures for images of {width}x{height} pixels.")));
            }
            Err(_) => return Err(silent()),
        };
        let unusable = |why: String| {
            Refused::for_good(format!(
                "The textures of the {headset}'s driver can't be used ({why}). It may draw with another graphics card than OpenVRX."
            ))
            .but_on(card_of(gpu, &loan.sets[0], size))
        };
        let textures = |set: &SwapTextureSet| {
            // Unused handles are 0; with fewer than three, the driver names
            // only those it has.
            let names = set.handles.iter().take_while(|name| **name != 0);
            names.map(|name| open_texture(gpu, set, *name, size)).collect::<Result<Vec<_>, _>>().map_err(unusable)
        };
        let textures = [textures(&loan.sets[0])?, textures(&loan.sets[1])?];
        if on_made_up_twin(gpu, &loan.sets[0], size).is_some() {
            tracing::warn!(
                "the driver of the {headset} draws on the made-up monitors' entry of {}, where it can't open the compositor's textures; \
                 the headset may stay dark until the program that makes up monitors is removed",
                gpu.name
            );
        }
        let finish = Finish::new(gpu)?;
        Ok(Self {
            textures,
            graded: None,
            guard: Guarded::new(gpu, [8, 8])?,
            stopwatch: Stopwatch::new(finish.fence().clone()).map_err(no_thread)?,
            finish,
            headset: headset.clone(),
            display: Arc::clone(&wanted.display),
            clock: SystemClock::new(),
            gpu: gpu.clone(),
            size,
            errands,
            loan,
            sender,
            answers,
            next: Some(next),
            drawn: None,
            handed_ns: 0,
            reported_ns: 0,
            period_ns: 0,
            feedback: Feedback::default(),
        })
    }

    /// Hear what the driver has said.
    fn listen(&mut self) {
        while let Ok(answer) = self.answers.try_recv() {
            if let Answer::Taken { next, planned_ns, vsync_ns, late } = answer {
                self.next = Some(next);
                // A driver that had to wait for a later refresh got the
                // picture too late for the right one.
                let missed = vsync_ns.is_some_and(|at| at.saturating_sub(planned_ns) > self.period_ns / 2);
                let late = late || missed && self.period_ns != 0;
                let mistimed = self.feedback.mistimed + u32::from(late);
                self.feedback = Feedback { vsync_ns, late: self.feedback.late || late, mistimed, ..Feedback::default() };
            }
        }
    }
}

impl Output for DriverDirect {
    fn name(&self) -> String {
        format!("The driver of the {}", self.headset)
    }

    /// Every picture goes there with the "HMD pose used to render this
    /// layer", and the headset at the other end does the rest.
    fn turns_pictures(&self) -> bool {
        true
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused> {
        self.listen();
        self.drawn = None;
        let Some(next) = self.next else { return Ok(()) };
        let eyes = [canvas.eye(0), canvas.eye(1)];
        if eyes.iter().any(|image| image.size != self.size) {
            // The display has changed; another output is on its way.
            return Ok(());
        }
        let mut targets = [0, 1].map(|eye| self.textures[eye].get(next[eye] as usize));
        let (Some(left), Some(right)) = (targets[0].take(), targets[1].take()) else {
            return Err(Refused::for_good(format!("The driver of the {} asks for a texture it doesn't have.", self.headset)));
        };
        if !painter.is_graded() {
            self.graded = None;
        } else if self.graded.is_none() {
            self.graded = Some(Image::new(&self.gpu, self.size)?);
        }
        if !self.guard.take()? {
            // It still reads the last picture.
            return Ok(());
        }
        let copied = eyes.iter().zip([left, right]).try_for_each(|(image, texture)| {
            let image = match &self.graded {
                Some(graded) => {
                    painter.copy_as_shown(image, [0.0, 0.0, 1.0, 1.0], &graded.target, graded.area())?;
                    graded
                }
                None => *image,
            };
            // SAFETY: plain COM call on the context of this thread, between
            // two textures of the same size and kind.
            unsafe { self.gpu.context.CopyResource(texture, &image.texture) };
            Ok::<_, windows::core::Error>(())
        });
        self.guard.give()?;
        copied?;
        let layers = [0, 1].map(|eye| DriverLayerEye {
            texture: self.loan.sets[eye].handles[next[eye] as usize],
            depth: 0,
            bounds: [0.0, 0.0, 1.0, 1.0],
            projection: rows(canvas.geometry.eyes[eye].fov),
            head_pose: moment.head.rows(),
            prediction_secs: 0.0,
        });
        self.drawn = Some(Delivery {
            driver: Arc::clone(&self.loan.driver),
            names: self.loan.names(),
            places: next,
            eyes: layers,
            moment: *moment,
            guard: self.guard.clone(),
            answers: self.sender.clone(),
        });
        Ok(())
    }

    fn present(&mut self, _: &Moment) -> Result<Shown, Refused> {
        let now_ns = shared_now_ns();
        let Some(delivery) = self.drawn.take() else {
            let waiting = self.next.is_none() && now_ns.saturating_sub(self.handed_ns) > STUCK_NS;
            return if waiting { Err(Refused::silent(&self.headset)) } else { Ok(Shown::Busy) };
        };
        let work = self.finish.send()?;
        self.stopwatch.start(work.number());
        self.next = None;
        self.handed_ns = now_ns;
        self.errands.leave(move || hand_over(delivery, &work));
        Ok(Shown::Yes)
    }

    fn feedback(&mut self, period_ns: u64) -> Option<Feedback> {
        self.period_ns = period_ns;
        self.listen();
        let mut feedback = std::mem::take(&mut self.feedback);
        // Drivers either report every refresh, or they have the compositor
        // wait for it in `PostPresent`.
        let reported = self.display.last_vsync().map(|at| self.clock.to_shared_ns(at));
        if let Some(at) = reported.filter(|at| shared_now_ns().saturating_sub(*at) < SILENCE_NS) {
            feedback.vsync_ns = (at != self.reported_ns).then_some(at);
            self.reported_ns = at;
        }
        (feedback != Feedback::default()).then(|| Feedback { way_ns: self.stopwatch.take(), ..feedback })
    }
}
