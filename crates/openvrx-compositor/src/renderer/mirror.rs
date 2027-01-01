//! What the headset shows, for others: the VR View on the desktop, and the
//! textures programs can open.
//!
//! The VR View gets its picture through shared memory, so it has to come back
//! from the graphics card.  Nothing waits for that: the card copies it into
//! memory the processor can read, some refreshes later it is there, and a
//! thread of its own puts it into the shared block.

mod framing;
mod rim;
mod steady;

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use glam::Quat;
use openvrx_core::display::DisplayGeometry;
use openvrx_ipc::shared::{
    MirrorBlock, MirrorRequest, SharedBlock, MIRROR_BOTH, MIRROR_COMBINED, MIRROR_LEFT, MIRROR_MAX_HEIGHT, MIRROR_MAX_WIDTH, MIRROR_RIGHT,
    MIRROR_STEADY, MIRROR_SYMMETRIC,
};

use self::framing::{scaled, Eye, Pair, Window};
use self::rim::{Ends, Learner};
use self::steady::{middle, Held, Steady, Tuning};
use super::backend::{Result, TargetView, Texture, RGBA8_IMAGE, RGBA8_SRGB};
use super::paint::back::{Back, Rows};
use super::paint::joined::Closeness;
use super::paint::rim::{Finder, Rims};
use super::paint::targets::Image;
use super::paint::tools::{copy_all, target_view};
use super::paint::{Canvas, Painter};
use crate::gpu::Gpu;

/// Pictures that can be on their way back at the same time.
const SLOTS: usize = 3;
/// Fastest the VR View gets pictures, whatever it asks for.
const MOST_FPS: u32 = 240;
/// Longest a picture may wait ([`MirrorRequest::latency_ms`]), and how many wait
/// at the most.
const MOST_LATENCY_MS: u32 = 200;
const MOST_WAITING: u64 = 12;
/// How often it is looked where the images end, for one picture of both eyes.
const RIM_NS: u64 = 45_000_000;
/// An image may be this much smaller than what the lens shows, and it still is
/// for what the program leaves out.
const LEAST_RIM: f32 = 0.7;

/// A texture programs have opened, with what an eye sees.
#[derive(Clone)]
pub struct MirrorTarget {
    texture: Texture,
    target: TargetView,
    size: [u32; 2],
}

impl MirrorTarget {
    /// For a texture of the format [`RGBA8_IMAGE`].  May be called on any thread.
    pub fn new(gpu: &Gpu, texture: &Texture, size: [u32; 2]) -> Result<Self> {
        Ok(Self { texture: texture.clone(), target: target_view(gpu, texture, RGBA8_SRGB, 1)?, size })
    }

    /// Bring it up to date.
    pub fn update(&self, painter: &Painter, image: &Image) -> Result<()> {
        if self.size == image.size && !painter.is_graded() {
            copy_all(painter.gpu(), &image.texture, &self.texture);
            return Ok(());
        }
        // The display's resolution was changed since a program opened it, or the
        // headset shows other colours.
        painter.copy_as_shown(image, [0.0, 0.0, 1.0, 1.0], &self.target, [0.0, 0.0, self.size[0] as f32, self.size[1] as f32])
    }
}

/// A picture the processor can read by now.
struct Parcel {
    rows: Rows,
    size: [u32; 2],
    slot: usize,
    shown_ns: u64,
    /// Where to say that it was copied.
    done: Sender<usize>,
}

/// Copies finished pictures into the shared block.
pub struct Courier {
    parcels: Option<Sender<Parcel>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Courier {
    /// Start it.
    pub fn start(block: Arc<SharedBlock<MirrorBlock>>) -> std::io::Result<Self> {
        let (parcels, received) = channel::<Parcel>();
        let thread = std::thread::Builder::new().name("compositor-view".into()).spawn(move || {
            let block: &MirrorBlock = &block;
            for parcel in received {
                let [width, height] = parcel.size;
                let row = width as usize * 4;
                // A picture nobody has room for is left out; the next one
                // comes soon.
                block.publish(width, height, parcel.shown_ns, |rgba| {
                    for (y, into) in rgba.chunks_exact_mut(row).enumerate() {
                        // SAFETY: the picture has `height` rows of so many
                        // bytes, and isn't given back before `done` was told.
                        into.copy_from_slice(unsafe { parcel.rows.row(y, row) });
                    }
                });
                let Parcel { rows, done, slot, .. } = parcel;
                // Let go of it first, so that its memory can be used again.
                drop(rows);
                // Nobody waits any more when the viewer has changed its
                // size; the memory went with the parcel then.
                let _ = done.send(slot);
            }
        })?;
        Ok(Self { parcels: Some(parcels), thread: Some(thread) })
    }
}

impl Drop for Courier {
    fn drop(&mut self) {
        self.parcels = None;
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("the thread that supplies the VR View has failed");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    /// The card copies a picture into it.
    Drawn {
        shown_ns: u64,
    },
    /// The courier reads it.
    Read,
}

/// Pictures of one size on their way to the VR View.
struct Ring {
    size: [u32; 2],
    small: Image,
    slots: [(Back, Slot); SLOTS],
    next: usize,
    oldest: usize,
    done: Receiver<usize>,
    sender: Sender<usize>,
}

impl Ring {
    fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let back = || Back::new(gpu, size, RGBA8_IMAGE).map(|back| (back, Slot::Free));
        let (sender, done) = channel();
        Ok(Self {
            size,
            small: Image::new(gpu, size)?,
            slots: [back()?, back()?, back()?],
            next: 0,
            oldest: 0,
            done,
            sender,
        })
    }

    /// Whether another picture can be sent on its way.
    fn has_room(&self) -> bool {
        self.slots[self.next].1 == Slot::Free
    }
}

/// The VR View's side of the frame loop.
#[derive(Default)]
pub struct View {
    ring: Option<Ring>,
    due_ns: u64,
    /// The eyes of the display it was last drawn for.
    eyes: Option<Known>,
    /// How close things are where both eyes' images meet in one picture.
    closeness: Option<Closeness>,
    steady: Steady,
    /// What the eyes would see without what the viewer doesn't want.
    apart: Option<[Image; 2]>,
    waiting: Waiting,
    /// Where the images of a display were found to end last.  It outlives the
    /// rest, so that it needn't be found out again before every picture.
    learnt: Option<(Arc<DisplayGeometry>, Rims)>,
}

/// The eyes of a display.
struct Known {
    of: Arc<DisplayGeometry>,
    eyes: [Eye; 2],
    /// Both as one, once that was wanted.
    joined: Option<Joined>,
}

impl Known {
    fn new(geometry: &Arc<DisplayGeometry>) -> Self {
        Self { of: Arc::clone(geometry), eyes: Eye::both(geometry), joined: None }
    }

    /// Go on with a display whose eyes have only moved: what was learnt about
    /// their images stays.  Returns whether it is one.
    fn follow(&mut self, geometry: &Arc<DisplayGeometry>) -> bool {
        if Arc::ptr_eq(&self.of, geometry) {
            return true;
        }
        if !self.of.is_same_but_for_places(geometry) {
            return false;
        }
        self.of = Arc::clone(geometry);
        self.eyes = [0, 1].map(|eye| self.eyes[eye].moved(geometry, eye));
        if let Some(joined) = &mut self.joined {
            joined.pair = joined.pair.moved(geometry);
        }
        true
    }
}

/// Both eyes as one, whose images end where they were found to.
struct Joined {
    pair: Pair,
    ends: Ends,
    learner: Learner,
    /// Asked with how the head was turned for the images, and when that was.
    finder: Finder<(Quat, u64)>,
    due_ns: u64,
}

impl Joined {
    /// `learnt`: where images of this `size` were found to end before.
    fn new(gpu: &Gpu, eyes: &[Eye; 2], learnt: Option<&Rims>, size: [u32; 2]) -> Result<Self> {
        let (ends, pair) = match learnt {
            Some(ends) => (*ends, Pair::new([0, 1].map(|eye| eyes[eye].ending(&ends[eye], size)))),
            None => ([eyes[0].rim(), eyes[1].rim()], Pair::new(eyes.clone())),
        };
        Ok(Self { pair, ends: Ends::new(ends), learner: Learner::default(), finder: Finder::new(gpu)?, due_ns: 0 })
    }

    /// Take in what was found, and go on to the picture of `now_ns`.  `size` is
    /// that of the images.  Returns where they end, if that is news.
    fn go_on(&mut self, gpu: &Gpu, eyes: &[Eye; 2], size: [u32; 2], now_ns: u64) -> Option<Rims> {
        let mut news = None;
        if let Some(((head, at_ns), found)) = self.finder.answer(gpu) {
            // A lens that shows the corners as well is no more than a guess.
            let least: Rims = [0, 1].map(|eye| eyes[eye].rim().map(|rim: f32| rim.min(0.5) * LEAST_RIM));
            if let Some(ends) = self.learner.see(&found, &least, &self.ends.goal, head, at_ns) {
                news = self.ends.learn(ends).then_some(ends);
            }
        }
        if self.ends.go_on(now_ns) {
            self.pair = Pair::new([0, 1].map(|eye| eyes[eye].ending(&self.ends.now[eye], size)));
        }
        news
    }

    /// Have the card look where these images end, if it is time to.
    fn look(&mut self, painter: &Painter, images: [&Image; 2], head: Quat, at_ns: u64) -> Result<()> {
        if self.finder.is_busy() || at_ns < self.due_ns {
            return Ok(());
        }
        self.due_ns = at_ns + RIM_NS;
        painter.find_rims(&mut self.finder, images, self.pair.eyes.middles, (head, at_ns))
    }
}

/// Pictures that are shown later, so that it is known by then where the head
/// goes.
#[derive(Default)]
struct Waiting {
    /// What they were made for: the view, and the size of each eye's image.
    of: (u32, [u32; 2]),
    kept: VecDeque<Kept>,
    /// Images to use again.
    spare: Vec<Image>,
}

struct Kept {
    images: Vec<Image>,
    head: Quat,
    at_ns: u64,
}

/// What the picture is made from.
struct Source<'a> {
    images: Vec<&'a Image>,
    /// Where the head was, and where the camera should look.
    head: Quat,
    goal: Quat,
    at_ns: u64,
}

impl View {
    /// What the VR View wants to see at this refresh, if anything.  Nothing
    /// while all pictures are still on their way: it would be thrown away.
    pub fn wanted(&mut self, block: &MirrorBlock, now_ns: u64, refresh_ns: u64) -> Option<MirrorRequest> {
        let Some(request) = block.wanted(now_ns) else {
            self.start_over();
            return None;
        };
        let room = self.ring.as_ref().is_none_or(Ring::has_room);
        // Half a refresh early is closer than half a refresh late.
        (room && now_ns + refresh_ns / 2 >= self.due_ns).then_some(request)
    }

    /// Nobody looks, or what was drawn last never got to the card: nothing of it
    /// stays but a few numbers.
    pub fn start_over(&mut self) {
        *self = Self { learnt: self.learnt.take(), ..Self::default() };
    }

    /// Images for what the headset shows in another way than the VR View, as
    /// large as those of the canvas.
    pub fn apart(&mut self, gpu: &Gpu, size: [u32; 2]) -> Result<&[Image; 2]> {
        if self.apart.as_ref().is_none_or(|images| images[0].size != size) {
            self.apart = None;
        }
        match &mut self.apart {
            Some(images) => Ok(images),
            empty => Ok(empty.insert([Image::new(gpu, size)?, Image::new(gpu, size)?])),
        }
    }

    /// Draw the picture it wants and send it on its way.  `head`: how it was
    /// turned for the canvas' images.  `apart`: the ones of [`Self::apart`] are
    /// to be shown instead.
    pub fn draw(&mut self, painter: &Painter, canvas: &Canvas, request: MirrorRequest, head: Quat, apart: bool, now_ns: u64) -> Result<()> {
        if !self.eyes.as_mut().is_some_and(|known| known.follow(&canvas.geometry)) {
            self.eyes = Some(Known::new(&canvas.geometry));
            self.steady.forget();
        }
        let Some(Known { eyes, joined, .. }) = &mut self.eyes else { return Ok(()) };
        if request.view == MIRROR_BOTH && request.flags & MIRROR_COMBINED != 0 {
            let size = canvas.eye(0).size;
            let both = match &mut *joined {
                Some(both) => both,
                empty => {
                    let of_this = |of: &Arc<DisplayGeometry>| of.is_same_but_for_places(&canvas.geometry);
                    let learnt = self.learnt.as_ref().filter(|(of, _)| of_this(of)).map(|(_, ends)| ends);
                    empty.insert(Joined::new(painter.gpu(), eyes, learnt, size)?)
                }
            };
            if let Some(ends) = both.go_on(painter.gpu(), eyes, size, now_ns) {
                self.learnt = Some((Arc::clone(&canvas.geometry), ends));
            }
        } else {
            (*joined, self.closeness) = (None, None);
        }
        let seen: &[usize] = match request.view {
            MIRROR_LEFT => &[0],
            MIRROR_RIGHT => &[1],
            _ => &[0, 1],
        };
        let one = joined.is_some();
        // How many pictures there are beside each other.
        let parts = if one { 1 } else { seen.len() };
        let shape = request.width.max(1) as f32 / parts as f32 / request.height.max(1) as f32;
        let mut windows: Vec<Window> = match joined {
            Some(both) => vec![both.pair.window(&request, shape)],
            None => seen.iter().map(|eye| eyes[*eye].window(&request, shape)).collect(),
        };
        same_scale(&mut windows);
        let image = canvas.eye(seen[0]).size;
        let edges = windows[0].edges;
        let pixels = edges.width() / eyes[seen[0]].fov.width() * image[0] as f32;
        let size = supplied(&request, parts, edges.width() / edges.height(), pixels);
        // While the window eases, every picture would have another size, and what
        // is on its way for the last one would be lost.
        let easing = joined.as_ref().is_some_and(|both| both.ends.now != both.ends.goal);
        let of_last = self.ring.as_ref().map(|ring| ring.size).filter(|last| easing && same_shape(*last, size));
        let size = of_last.unwrap_or(size);
        if self.ring.as_ref().is_none_or(|r| r.size != size) {
            // Pictures that are still on their way are for the old size.
            self.ring = None;
            self.ring = Some(Ring::new(painter.gpu(), size)?);
        }
        let Some(ring) = &mut self.ring else { return Ok(()) };
        if !ring.has_room() {
            return Ok(());
        }
        let steadied = request.flags & MIRROR_STEADY != 0;
        let latency_ns = if steadied { u64::from(request.latency_ms.min(MOST_LATENCY_MS)) * 1_000_000 } else { 0 };
        // Those that wait take memory, so there are only so many.
        let interval_ns = (1_000_000_000 / u64::from(request.fps.clamp(1, MOST_FPS))).max(latency_ns / MOST_WAITING);
        // Counted on from when it was due, so that there are as many as were
        // asked for, also when the headset doesn't refresh in step with them.
        self.due_ns = if self.due_ns + interval_ns > now_ns { self.due_ns + interval_ns } else { now_ns + interval_ns };

        let images: Vec<&Image> = seen.iter().map(|eye| self.apart.as_ref().filter(|_| apart).map_or(canvas.eye(*eye), |apart| &apart[*eye])).collect();
        let source = if latency_ns == 0 {
            self.waiting = Waiting::default();
            Source { images, head, goal: head, at_ns: now_ns }
        } else {
            // No more texels than the picture has pixels.
            let share = (size[0] as f32 / parts as f32 / pixels).min(1.0);
            let small = image.map(|side| ((side as f32 * share).ceil() as u32).clamp(1, side));
            self.waiting.keep(painter, (request.view, small), &images, head, now_ns)?;
            match self.waiting.next(now_ns, latency_ns) {
                Some(source) => source,
                None => return Ok(()),
            }
        };

        let [width, height] = [size[0] as f32 / parts as f32, size[1] as f32];
        let into = |n: usize| {
            let left = (n as f32 * width).floor();
            [left, 0.0, if n + 1 == parts { size[0] as f32 - left } else { width.floor() }, height]
        };
        let held = if steadied {
            let fits = |turn: Quat, scale: f32| {
                if let Some(both) = &joined {
                    return both.pair.holds(turn * windows[0].plane, scaled(windows[0].edges, scale));
                }
                let mut eyes = seen.iter().map(|eye| &eyes[*eye]).zip(&windows);
                eyes.all(|(eye, window)| eye.holds(eye.cant.inverse() * turn * window.plane, scaled(window.edges, scale)))
            };
            self.steady.follow(source.head, source.goal, source.at_ns, &Tuning::of(&request), fits)
        } else {
            self.steady.forget();
            Held { turn: Quat::IDENTITY, scale: 1.0 }
        };
        let target = &ring.small.target;
        if let Some(both) = joined {
            let closeness = match &mut self.closeness {
                Some(closeness) => closeness,
                empty => empty.insert(Closeness::new(painter.gpu())?),
            };
            let (images, window) = ([source.images[0], source.images[1]], &windows[0]);
            let turn = eyes[0].cant.inverse() * held.turn * window.plane;
            painter.joined(images, &both.pair.eyes, closeness, source.at_ns, turn, scaled(window.edges, held.scale), target, into(0))?;
            both.look(painter, images, source.head, source.at_ns)?;
        }
        for (n, (eye, window)) in seen.iter().map(|eye| &eyes[*eye]).zip(&windows).enumerate().filter(|_| !one) {
            if !steadied && request.flags & MIRROR_SYMMETRIC == 0 {
                painter.copy_as_shown(source.images[n], eye.part(window.edges), target, into(n))?;
            } else {
                let turn = eye.cant.inverse() * held.turn * window.plane;
                painter.turned(source.images[n], eye.fov, turn, scaled(window.edges, held.scale), target, into(n))?;
            }
        }
        let slot = &mut ring.slots[ring.next];
        slot.0.ask(painter.gpu(), &ring.small.texture)?;
        slot.1 = Slot::Drawn { shown_ns: now_ns };
        ring.next = (ring.next + 1) % SLOTS;
        Ok(())
    }

    /// Pass on what has come back.  Returns whether more is on its way.
    pub fn collect(&mut self, gpu: &Gpu, courier: &Courier) -> bool {
        let Some(ring) = &mut self.ring else { return false };
        while let Ok(slot) = ring.done.try_recv() {
            // The courier doesn't read it any more.
            ring.slots[slot].0.done(gpu);
            ring.slots[slot].1 = Slot::Free;
        }
        while let Slot::Drawn { shown_ns } = ring.slots[ring.oldest].1 {
            let (back, state) = &mut ring.slots[ring.oldest];
            let Some(rows) = back.rows(gpu) else { break };
            *state = Slot::Read;
            let parcel = Parcel { rows, size: ring.size, slot: ring.oldest, shown_ns, done: ring.sender.clone() };
            if let Some(parcels) = &courier.parcels {
                // The courier only stops after the frame loop has.
                let _ = parcels.send(parcel);
            }
            ring.oldest = (ring.oldest + 1) % SLOTS;
        }
        ring.slots.iter().any(|(_, state)| *state != Slot::Free)
    }
}

impl Waiting {
    /// Copy what the eyes see now, in this size.  The user's colours come when it
    /// is shown.
    fn keep(&mut self, painter: &Painter, of: (u32, [u32; 2]), images: &[&Image], head: Quat, at_ns: u64) -> Result<()> {
        if self.of.0 != of.0 {
            *self = Self::default();
        }
        // Those that wait are shown in any size, or the view would stand still
        // whenever the window changes a little.
        self.of = of;
        self.spare.retain(|image| image.size == of.1);
        let mut copies = Vec::with_capacity(images.len());
        for image in images {
            let copy = match self.spare.pop() {
                Some(copy) => copy,
                None => Image::new(painter.gpu(), of.1)?,
            };
            if copy.size == image.size {
                copy_all(painter.gpu(), &image.texture, &copy.texture);
            } else {
                painter.copy(image, [0.0, 0.0, 1.0, 1.0], &copy.target, copy.area())?;
            }
            copies.push(copy);
        }
        self.kept.push_back(Kept { images: copies, head, at_ns });
        Ok(())
    }

    /// The picture whose turn it is, which is the newest that has waited long
    /// enough.
    fn next(&mut self, now_ns: u64, latency_ns: u64) -> Option<Source<'_>> {
        while self.kept.get(1).is_some_and(|kept| kept.at_ns + latency_ns <= now_ns) {
            if let Some(shown) = self.kept.pop_front() {
                self.spare.extend(shown.images);
            }
        }
        let goal = middle(self.kept.iter().map(|kept| kept.head))?;
        let kept = self.kept.front().filter(|kept| kept.at_ns + latency_ns <= now_ns)?;
        Some(Source { images: kept.images.iter().collect(), head: kept.head, goal, at_ns: kept.at_ns })
    }
}

/// Both eyes see everything in the same size.
fn same_scale(windows: &mut [Window]) {
    let least = windows.iter().map(|window| window.edges.height()).fold(f32::INFINITY, f32::min);
    for window in windows {
        window.edges = scaled(window.edges, least / window.edges.height().max(1e-6));
    }
}

/// Whether two pictures have the same width by height, but for whole pixels.
fn same_shape(a: [u32; 2], b: [u32; 2]) -> bool {
    let across = |a: [u32; 2], b: [u32; 2]| u64::from(a[0]) * u64::from(b[1]);
    across(a, b).abs_diff(across(b, a)) <= [a, b].iter().flatten().map(|side| u64::from(*side)).sum::<u64>()
}

/// The size of the picture for a viewer who sees `eyes` side by side, each of
/// this `shape` (width by height) and with so many `pixels` of its image from
/// left to right.  It is as large as there is room for, but has no more pixels
/// than there are: the viewer enlarges it as well as the card would, and every
/// pixel has to come back from the card while a game needs it.
fn supplied(request: &MirrorRequest, eyes: usize, shape: f32, pixels: f32) -> [u32; 2] {
    let wanted = [request.width.max(1) as f32, request.height.max(1) as f32];
    let shape = (shape * eyes as f32).clamp(1e-3, 1e3);
    let whole = if wanted[0] / wanted[1] > shape { [wanted[1] * shape, wanted[1]] } else { [wanted[0], wanted[0] / shape] };
    let room = (MIRROR_MAX_WIDTH as f32 / whole[0]).min(MIRROR_MAX_HEIGHT as f32 / whole[1]);
    let scale = (pixels * eyes as f32 / whole[0]).min(room).min(1.0);
    let side = |side: f32, most: usize| ((side * scale).round() as u32).clamp(1, most as u32);
    [side(whole[0], MIRROR_MAX_WIDTH), side(whole[1], MIRROR_MAX_HEIGHT)]
}

#[cfg(test)]
mod tests;
