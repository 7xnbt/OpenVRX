//! Which way of sharing textures is used, and the change to the other one
//! when a driver doesn't keep what it promises.
//!
//! A driver lists the extensions for memory objects, and may still refuse to
//! open what Direct3D shares: which kinds of handles they take is another
//! matter.  Such a driver usually has `WGL_NV_DX_interop2` as well, which is
//! older and on every maker's cards.  Whether it works shows when the session's
//! fence or the first swapchain is opened, and up to then nothing is lost by
//! starting over.

use std::os::windows::io::OwnedHandle;
use std::sync::Arc;

use openvrx_ipc::session::SwapchainRequest;

use super::context::{Context, Gl};
use super::interop::Interop;
use super::memory::MemoryObjects;
use super::{no_fence, refuse, Image, Sharing, Way};
use crate::ClientError;

/// The way in use.
pub(super) struct Chosen {
    way: Arc<dyn Way>,
    sharing: Sharing,
    /// The other one may take its place.
    may_change: bool,
    /// The session's fence, in case the other way has to open it again.
    fence: Option<OwnedHandle>,
}

fn open(sharing: Sharing, context: &Arc<Context>, gl: &Gl<'_>) -> Result<Arc<dyn Way>, ClientError> {
    Ok(match sharing {
        Sharing::MemoryObjects => Arc::new(MemoryObjects::new(context, gl)?),
        Sharing::Interop => Arc::new(Interop::new(context, gl)?),
    })
}

impl Chosen {
    /// The way the context was found to have.
    pub(super) fn new(context: &Arc<Context>, gl: &Gl<'_>, may_change: bool) -> Result<Self, ClientError> {
        let sharing = context.sharing;
        let may_change = may_change && sharing == Sharing::MemoryObjects;
        let mut chosen = Self { way: Arc::new(EmptyPromise { luid: None }), sharing, may_change, fence: None };
        match open(sharing, context, gl) {
            Ok(way) => chosen.way = way,
            Err(error) => chosen.change(context, gl, &error)?,
        }
        Ok(chosen)
    }

    /// See [`super::OpenGl::with_empty_promises`].
    pub(super) fn empty_promise(context: &Arc<Context>, gl: &Gl<'_>) -> Result<Self, ClientError> {
        let luid = MemoryObjects::new(context, gl)?.luid();
        Ok(Self { way: Arc::new(EmptyPromise { luid }), sharing: Sharing::MemoryObjects, may_change: true, fence: None })
    }

    pub(super) fn way(&self) -> Arc<dyn Way> {
        Arc::clone(&self.way)
    }

    pub(super) fn sharing(&self) -> Sharing {
        self.sharing
    }

    /// Open the session's fence, in the other way if need be.
    pub(super) fn open_fence(&mut self, context: &Arc<Context>, gl: &Gl<'_>, fence: OwnedHandle) -> Result<(), ClientError> {
        let opened = self.way.open_fence(gl, &fence);
        self.fence = Some(fence);
        // `change` opens the fence as well.
        opened.or_else(|error| self.change(context, gl, &error))
    }

    /// Go over to the other way, because of `error`, which is returned when
    /// there is no other one, or that doesn't work either.
    pub(super) fn change(&mut self, context: &Arc<Context>, gl: &Gl<'_>, error: &ClientError) -> Result<(), ClientError> {
        if !self.may_change {
            return Err(error.clone());
        }
        gl.forget_errors();
        let other = open(Sharing::Interop, context, gl).and_then(|way| {
            self.fence.as_ref().map_or(Ok(()), |fence| way.open_fence(gl, fence))?;
            Ok(way)
        });
        match other {
            Ok(way) => {
                tracing::info!(%error, "the driver for OpenGL can't share with memory objects; it shares with WGL_NV_DX_interop2 instead");
                (self.way, self.sharing, self.may_change) = (way, Sharing::Interop, false);
                Ok(())
            }
            Err(second) => {
                tracing::debug!(%second, "WGL_NV_DX_interop2 doesn't work either");
                gl.forget_errors();
                Err(error.clone())
            }
        }
    }
}

/// A way that opens nothing.
struct EmptyPromise {
    luid: Option<u64>,
}

impl Way for EmptyPromise {
    fn luid(&self) -> Option<u64> {
        self.luid
    }

    fn open_fence(&self, _: &Gl<'_>, _: &OwnedHandle) -> Result<(), ClientError> {
        // Some drivers refuse only the textures, which is noticed later.
        Ok(())
    }

    fn open_image(&self, _: &Gl<'_>, _: &OwnedHandle, request: &SwapchainRequest, _: u32) -> Result<Image, ClientError> {
        Err(refuse(format_args!("this driver opens no shared textures ({request:?})")))
    }

    fn signal(&self, _: &Gl<'_>, _: u64, _: &[Arc<Image>]) -> Result<(), ClientError> {
        Err(no_fence())
    }
}
