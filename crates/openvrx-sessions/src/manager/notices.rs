//! Short messages programs have for the user.  The dashboard shows them.

use openvrx_ipc::events;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppErrorCode, AppResponse, Notice};
use openvrx_ipc::shared::AppEvent;

use super::{has_dashboard, refuse, Answer, Inner, SessionManager};
use crate::lock;

/// Longest message in bytes.
const MAX_TEXT: usize = 1024;
/// Notices a program may have at once.
const MAX_NOTICES: usize = 32;

pub(super) struct NoticeRecord {
    notice: Notice,
    user_value: u64,
}

impl SessionManager {
    pub(super) fn notify(&self, client: &ClientIdentity, text: String, overlay: Option<u32>, lasting: bool, user_value: u64) -> Answer {
        let session = self.session_of(client)?;
        if let Some(overlay) = overlay {
            self.own_overlay(client, overlay)?;
        }
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(refuse(AppErrorCode::Invalid, format!("a notice has between one character and {MAX_TEXT} bytes")));
        }
        let mut inner = lock(&self.inner);
        if !has_dashboard(&inner) {
            return Err(refuse(AppErrorCode::NotFound, "the dashboard isn't running, so nobody would show it"));
        }
        if inner.notices.values().filter(|n| n.notice.session == session).count() >= MAX_NOTICES {
            return Err(refuse(AppErrorCode::Invalid, format!("the program already has {MAX_NOTICES} notices")));
        }
        let from = match overlay.and_then(|id| inner.overlays.get(&id)).map(|o| o.name.trim()).filter(|name| !name.is_empty()) {
            Some(name) => name.to_owned(),
            None => inner.sessions.get(&session).map(|s| s.request.name.clone()).unwrap_or_default(),
        };
        inner.last_notice += 1;
        let notice = inner.last_notice;
        inner.notices.insert(notice, NoticeRecord { notice: Notice { notice, session, from, text, lasting }, user_value });
        self.tell_dashboard(&inner, events::NOTICES_CHANGED, notice);
        Ok(AppResponse::Notice { notice })
    }

    pub(super) fn remove_notice(&self, client: &ClientIdentity, notice: u32) -> Answer {
        let session = self.session_of(client)?;
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let ours = inner.sessions.get(&session).is_some_and(|s| s.trusted);
        let theirs = inner.notices.get(&notice).is_some_and(|n| ours || n.notice.session == session);
        let record = if theirs { inner.notices.remove(&notice) } else { None };
        let record = record.ok_or_else(|| refuse(AppErrorCode::NotFound, format!("there is no notice {notice}")))?;
        self.announce_gone(inner, &record);
        Ok(AppResponse::Done)
    }

    /// Tell whoever made a notice, and the dashboard, that it is gone.
    fn announce_gone(&self, inner: &Inner, record: &NoticeRecord) {
        let mut data = [0; 8];
        data[0] = record.user_value as u32;
        data[1] = (record.user_value >> 32) as u32;
        data[2] = record.notice.notice;
        self.publisher.announce(AppEvent {
            kind: events::NOTICE_DESTROYED,
            device: u32::MAX,
            session: record.notice.session,
            data,
            ..Default::default()
        });
        self.tell_dashboard(inner, events::NOTICES_CHANGED, 0);
    }

    /// The program behind them ended.
    pub(super) fn forget_notices_of(&self, inner: &mut Inner, session: u32) {
        let before = inner.notices.len();
        inner.notices.retain(|_, n| n.notice.session != session);
        if inner.notices.len() != before {
            self.tell_dashboard(inner, events::NOTICES_CHANGED, 0);
        }
    }

    pub(super) fn notices(&self) -> Vec<Notice> {
        lock(&self.inner).notices.values().map(|n| n.notice.clone()).collect()
    }

    /// A notice of the runtime itself, which belongs to no session (its
    /// session is 0).  The dashboard shows it until it or
    /// [`remove_runtime_notice`](Self::remove_runtime_notice) takes it away.
    /// Returns its number, or `None` when no dashboard runs to show it.
    pub fn runtime_notice(&self, from: &str, text: &str) -> Option<u32> {
        self.add_runtime_notice(from, text, true)
    }

    /// The same, but the dashboard takes it away itself after some seconds.
    pub(super) fn passing_notice(&self, from: &str, text: &str) -> Option<u32> {
        self.add_runtime_notice(from, text, false)
    }

    fn add_runtime_notice(&self, from: &str, text: &str, lasting: bool) -> Option<u32> {
        let text: String = text.chars().take(MAX_TEXT / 4).collect();
        let mut inner = lock(&self.inner);
        if !has_dashboard(&inner) || text.trim().is_empty() {
            return None;
        }
        inner.last_notice += 1;
        let notice = inner.last_notice;
        let record = Notice { notice, session: 0, from: from.to_owned(), text, lasting };
        inner.notices.insert(notice, NoticeRecord { notice: record, user_value: 0 });
        self.tell_dashboard(&inner, events::NOTICES_CHANGED, notice);
        Some(notice)
    }

    /// Take away a notice of the runtime, if it is still there.
    pub fn remove_runtime_notice(&self, notice: u32) {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        if inner.notices.get(&notice).is_some_and(|n| n.notice.session == 0) {
            if let Some(record) = inner.notices.remove(&notice) {
                self.announce_gone(inner, &record);
            }
        }
    }
}
