//! `IVRNotifications`: short messages to the user, which the dashboard
//! shows.

use std::collections::HashMap;
use std::sync::Mutex;

use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse};

use super::overlay;
use crate::abi::{error_codes, method, In, Method, Out, Text};
use crate::program::{lock, Program};
use crate::types::overlay::NotificationBitmap;

error_codes! {
    /// Why a message isn't shown (`EVRNotificationError`).
    pub struct NotificationError, failed = SERVICE_UNAVAILABLE {
        /// It is.
        OK = 0,
        /// There is none with this number.
        INVALID_NOTIFICATION_ID = 100,
        /// The program has too many already.
        NOTIFICATION_QUEUE_FULL = 101,
        /// It has to be about one of the program's overlays.
        INVALID_OVERLAY_HANDLE = 102,
        /// There is one with the same user value.
        SYSTEM_WITH_USER_VALUE_ALREADY_EXISTS = 103,
        /// Nobody would show it.
        SERVICE_UNAVAILABLE = 104,
    }
}

/// The methods.
pub const METHODS: &[Method] = &[method("CreateNotification", create_notification), method("RemoveNotification", remove_notification)];

/// What has to be remembered.
#[derive(Default)]
pub struct State {
    /// Notices with a user value that no other may have.
    unique: Mutex<HashMap<u32, u64>>,
}

/// Longest text in bytes (`k_unNotificationTextMaxSize`, with the zero).
const LONGEST: usize = 255;
/// `EVRNotificationType_Persistent`.
const PERSISTENT: i32 = 1;
/// `EVRNotificationType_Transient_SystemWithUserValue`.
const WITH_USER_VALUE: i32 = 2;

/// The notice is gone: the dashboard has shown it, or somebody removed it.
pub fn gone(program: &Program, notice: u32) {
    lock(&program.states.notifications.unique).remove(&notice);
}

fn cut(text: &str) -> &str {
    let mut end = text.len().min(LONGEST);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The dashboard shows the text and who it is from.  It has no place for a
/// picture, and one look for all of them.
#[allow(clippy::too_many_arguments)] // as many as the method has
fn create_notification(
    program: &Program,
    handle: u64,
    user_value: u64,
    kind: i32,
    text: Text,
    style: i32,
    image: In<NotificationBitmap>,
    notice: Out<u32>,
) -> NotificationError {
    let Some(overlay) = overlay::own_id(program, handle) else { return NotificationError::INVALID_OVERLAY_HANDLE };
    program.events.look(program);
    let state = &program.states.notifications;
    if kind == WITH_USER_VALUE && lock(&state.unique).values().any(|value| *value == user_value) {
        return NotificationError::SYSTEM_WITH_USER_VALUE_ALREADY_EXISTS;
    }
    if style != 0 || !image.address().is_null() {
        tracing::debug!(style, "the style and the picture of a notification aren't shown");
    }
    let text = cut(text.or_empty()).to_owned();
    if text.trim().is_empty() {
        tracing::warn!("a notification without text can't be shown");
        return NotificationError::SERVICE_UNAVAILABLE;
    }
    match program.link().app(AppRequest::Notify { text, overlay: Some(overlay), lasting: kind == PERSISTENT, user_value }) {
        Ok(AppResponse::Notice { notice: number }) => {
            if kind == WITH_USER_VALUE {
                lock(&state.unique).insert(number, user_value);
            }
            notice.write(number);
            NotificationError::OK
        }
        Ok(other) => {
            tracing::warn!(?other, "the runtime answered something else than was asked");
            NotificationError::SERVICE_UNAVAILABLE
        }
        Err(error) => {
            tracing::warn!("a notification can't be shown: {error}");
            match error.code() {
                // The text was checked before.
                Some(AppErrorCode::Invalid) => NotificationError::NOTIFICATION_QUEUE_FULL,
                _ => NotificationError::SERVICE_UNAVAILABLE,
            }
        }
    }
}

fn remove_notification(program: &Program, notice: u32) -> NotificationError {
    match program.link().tell(AppRequest::RemoveNotice { notice }) {
        Ok(()) => {
            gone(program, notice);
            NotificationError::OK
        }
        Err(error) if matches!(error.code(), Some(AppErrorCode::NotFound | AppErrorCode::NoSession)) => {
            NotificationError::INVALID_NOTIFICATION_ID
        }
        Err(error) => {
            tracing::warn!(notice, "a notification can't be removed: {error}");
            NotificationError::SERVICE_UNAVAILABLE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_between_characters() {
        assert_eq!(cut("short"), "short");
        assert_eq!(cut(&"x".repeat(300)).len(), 255);
        assert_eq!(cut(&"ü".repeat(200)).len(), 254);
    }
}
