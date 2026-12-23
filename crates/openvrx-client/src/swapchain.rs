//! Textures that a program draws into and the compositor shows.
//!
//! A swapchain has a few images, usually four: one is on the display, one or
//! two may be waiting for the GPU or their refresh, and one is free to draw
//! into.  They are handed
//! out in turn, and which of them are free follows from what the compositor
//! announces in shared memory ([`openvrx_ipc::shared`] has the rules).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openvrx_ipc::session::{AppRequest, SwapchainRequest};
use openvrx_ipc::shared::ImageRef;

use crate::connection::lock;
use crate::session::Session;
use crate::ClientError;

/// [`Use::overlay`]: on an overlay right now.
const SHOWN: u64 = u64::MAX;

/// Who uses an image.
#[derive(Debug, Default)]
struct Use {
    /// Last frame that contains it, 0 for none.
    frame: AtomicU64,
    /// The overlay update that replaced it, [`SHOWN`] while nothing has, 0
    /// when it is on no overlay.
    overlay: AtomicU64,
}

impl Use {
    fn is_free(&self, latched: u64, overlays_latched: u64) -> bool {
        let (frame, overlay) = (self.frame.load(Ordering::Acquire), self.overlay.load(Ordering::Acquire));
        // `frame == latched` is the one on the display.
        (frame == 0 || frame < latched) && (overlay == 0 || (overlay != SHOWN && overlay <= overlays_latched))
    }
}

#[derive(Debug, Default)]
struct Rotation {
    next: u32,
    /// Images the program has, oldest first, and whether it waited for them.
    acquired: VecDeque<(u32, bool)>,
    /// The image drawn last.
    released: Option<u32>,
}

impl Rotation {
    /// See [`Swapchain::acquire`].
    fn acquire(&mut self, count: u32) -> Option<u32> {
        if self.acquired.len() as u32 >= count || (count == 1 && self.released.is_some()) {
            return None;
        }
        let image = self.next;
        self.next = (image + 1) % count;
        self.acquired.push_back((image, false));
        Some(image)
    }

    /// See [`Swapchain::put_back`].  False when the image stays taken.
    fn put_back(&mut self, image: u32) -> bool {
        let is_last = self.acquired.back().is_some_and(|(last, _)| *last == image);
        if is_last {
            self.acquired.pop_back();
            self.next = image;
        }
        is_last
    }
}

/// A program's textures.  Dropping it frees them; the compositor keeps
/// showing the last image until another replaces it.
pub struct Swapchain {
    session: Arc<Session>,
    id: u32,
    request: SwapchainRequest,
    uses: Vec<Use>,
    rotation: Mutex<Rotation>,
}

impl Swapchain {
    pub(crate) fn new(session: Arc<Session>, id: u32, request: SwapchainRequest, images: u32) -> Self {
        Self { session, id, request, uses: (0..images).map(|_| Use::default()).collect(), rotation: Mutex::default() }
    }

    /// Its number.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// What was asked for.
    pub fn request(&self) -> &SwapchainRequest {
        &self.request
    }

    /// Number of images.
    pub fn image_count(&self) -> u32 {
        self.uses.len() as u32
    }

    /// Take the next image.  It may still be on the display: call
    /// [`Swapchain::wait`] before drawing.  `None` when the program has all
    /// of them already, or wants a second one of a swapchain with a single
    /// image.
    pub fn acquire(&self) -> Option<u32> {
        lock(&self.rotation).acquire(self.image_count())
    }

    /// The program didn't get `image` after all, so it is the next one again.
    /// If another thread has taken one since, that would mix up the order,
    /// and the image stays taken.
    pub(crate) fn put_back(&self, image: u32) {
        if !lock(&self.rotation).put_back(image) {
            tracing::warn!(swapchain = self.id, image, "an image can't be used any more, because threads took images at once");
        }
    }

    /// Wait until the oldest image that was taken and not yet waited for can
    /// be drawn into.  Returns which one it is; `None` when there is none.
    pub fn wait(&self, timeout: Duration) -> Result<Option<u32>, ClientError> {
        let Some(image) = lock(&self.rotation).acquired.iter().find(|(_, waited)| !waited).map(|(image, _)| *image) else {
            return Ok(None);
        };
        self.wait_free(image, timeout)?;
        if let Some(entry) = lock(&self.rotation).acquired.iter_mut().find(|(i, waited)| *i == image && !waited) {
            entry.1 = true;
        }
        Ok(Some(image))
    }

    /// Wait until nobody uses `image`.
    pub fn wait_free(&self, image: u32, timeout: Duration) -> Result<(), ClientError> {
        let deadline = Instant::now() + timeout;
        while !self.is_free(image) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ClientError::Timeout);
            }
            if !self.session.link().is_alive() {
                return Err(ClientError::Disconnected("the runtime has ended".into()));
            }
            self.session.wait_images(left);
        }
        Ok(())
    }

    /// True when `image` can be drawn into.
    pub fn is_free(&self, image: u32) -> bool {
        let latched = self.session.latched().load(Ordering::Acquire);
        let overlays = self.session.overlays_latched().load(Ordering::Acquire);
        self.uses.get(image as usize).is_some_and(|u| u.is_free(latched, overlays))
    }

    /// The program is done with the oldest image it took (and waited for).
    /// Returns which one it is; `None` when there is none.
    pub fn release(&self) -> Option<u32> {
        let mut rotation = lock(&self.rotation);
        let (image, waited) = *rotation.acquired.front()?;
        if !waited {
            return None;
        }
        rotation.acquired.pop_front();
        rotation.released = Some(image);
        Some(image)
    }

    /// Take an image, wait for it and give it back in one go: for programs
    /// that fill it right away, before anybody else could take one.
    pub fn next_image(&self, timeout: Duration) -> Result<u32, ClientError> {
        let image = self.acquire().ok_or_else(|| ClientError::Graphics("every image of the swapchain is taken".into()))?;
        // To be tried again next time.
        self.wait(timeout).inspect_err(|_| self.put_back(image))?;
        self.release().ok_or_else(|| ClientError::Graphics("the swapchain's images are used out of order".into()))
    }

    /// The image released last, which is the one a frame shows.
    pub fn latest(&self) -> Option<u32> {
        lock(&self.rotation).released
    }

    /// Refer to a slice of `image` in a layer.
    pub fn image_ref(&self, image: u32, slice: u32) -> ImageRef {
        ImageRef { swapchain: self.id, image, slice, reserved: 0 }
    }

    /// Frame `number` contains `image`.
    pub(crate) fn used_by_frame(&self, image: u32, number: u64) {
        if let Some(entry) = self.uses.get(image as usize) {
            entry.frame.fetch_max(number, Ordering::AcqRel);
        }
    }

    pub(crate) fn shown_on_overlay(&self, image: u32) {
        if let Some(entry) = self.uses.get(image as usize) {
            entry.overlay.store(SHOWN, Ordering::Release);
        }
    }

    /// Overlay update `update` replaced `image`; 0 when it is simply gone.
    pub(crate) fn replaced_on_overlay(&self, image: u32, update: u64) {
        if let Some(entry) = self.uses.get(image as usize) {
            entry.overlay.store(update, Ordering::Release);
        }
    }
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        let link = self.session.link();
        if link.is_alive() {
            if let Err(error) = link.tell(AppRequest::DestroySwapchain { swapchain: self.id }) {
                tracing::warn!(%error, swapchain = self.id, "a swapchain could not be freed");
            }
        }
    }
}

impl std::fmt::Debug for Swapchain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Swapchain").field("id", &self.id).field("request", &self.request).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_that_nobody_got_is_the_next_one_again() {
        let mut rotation = Rotation::default();
        assert_eq!([rotation.acquire(3), rotation.acquire(3)], [Some(0), Some(1)]);
        assert!(rotation.put_back(1));
        assert_eq!(rotation.acquire(3), Some(1));
        assert!(!rotation.put_back(0), "another one was taken since");
        assert_eq!([rotation.acquire(3), rotation.acquire(3)], [Some(2), None]);
    }

    #[test]
    fn an_image_is_free_once_a_newer_frame_is_shown() {
        let image = Use::default();
        assert!(image.is_free(0, 0));
        image.frame.store(5, Ordering::Release);
        for latched in [0, 4, 5] {
            assert!(!image.is_free(latched, 0), "frame 5 is shown or yet to come at {latched}");
        }
        assert!(image.is_free(6, 0));
    }

    #[test]
    fn an_overlay_keeps_its_image_until_the_next_one_is_up() {
        let image = Use::default();
        image.overlay.store(SHOWN, Ordering::Release);
        assert!(!image.is_free(0, u64::MAX - 1));
        image.overlay.store(8, Ordering::Release);
        assert!(!image.is_free(0, 7));
        assert!(image.is_free(0, 8));
    }
}
