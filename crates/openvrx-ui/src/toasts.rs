//! Notifications, shown in a small always-on-top window next to the status
//! window or in a corner of the screen.

use std::sync::Arc;
use std::time::Duration;

use egui::{pos2, vec2, Align2, Color32, FontId, Frame, Galley, Id, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, ViewportId};
use openvrx_brand::elements::Element;
use openvrx_brand::motion::easing;
use openvrx_brand::theme::{font, palette, Palette, Tone};
use openvrx_brand::{icons, metrics, styled};

use crate::model::Notice;
use crate::platform;
use crate::prefs::{NoticePlace, Notices, Prefs};
use crate::skin::{self, BackgroundCache, Ink};

const TITLE: &str = "OpenVRX notifications";

/// Space around the notifications inside their window.
const MARGIN: f32 = 10.0;
/// Narrowest a notification gets: the status window's own minimum.
const MIN_WIDTH: f32 = 262.0;
/// Width in a corner of the screen.
const CORNER_WIDTH: f32 = 310.0;

struct Toast {
    id: u64,
    notice: Notice,
    born: f64,
    closing: Option<f64>,
    background: BackgroundCache,
}

/// The notifications that are shown.
#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
    next_id: u64,
    /// The current window has been shown.
    shown: bool,
}

/// The text of a notification, wrapped to its width: messages say what went
/// wrong and where to look, so they are shown whole.
struct ToastText {
    width: f32,
    title: Arc<Galley>,
    body: Option<Arc<Galley>>,
}

impl ToastText {
    /// Room left of the text, for the icon, and right of it.
    const LEFT: f32 = 38.0;
    const RIGHT: f32 = 12.0;

    /// Room above and below.
    fn pad() -> f32 {
        metrics::gap(11.0)
    }

    /// `notice` in a notification of this width.
    fn new(ctx: &egui::Context, notice: &Notice, width: f32, p: &Palette) -> ToastText {
        let wrapped = |text: &str, font: FontId, color: Color32, max_rows: usize| {
            let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
            job.wrap.max_width = width - Self::LEFT - Self::RIGHT;
            job.wrap.max_rows = max_rows;
            ctx.fonts(|f| f.layout_job(job))
        };
        let s = styled::with(Element::Toast, p);
        // The body keeps its size relative to the title.
        let title = s.text_size(13.3);
        ToastText {
            width,
            title: wrapped(&notice.title, font::semibold(title), s.text(p.text_strong), 4),
            body: (!notice.body.is_empty()).then(|| wrapped(&notice.body, font::regular(title * 12.0 / 13.3), p.text_dim, 12)),
        }
    }

    /// Height of the notification.
    fn height(&self) -> f32 {
        Self::pad() * 2.0 + self.title.size().y + self.body.as_ref().map_or(0.0, |body| 2.0 + body.size().y)
    }

    fn paint(&self, painter: &Painter, rect: Rect, tone: Tone, p: &Palette) {
        let icon = match tone {
            Tone::Ok => icons::CHECK_CIRCLE,
            Tone::Warn => icons::WARNING,
            Tone::Bad => icons::WARNING_CIRCLE,
            _ => icons::INFO,
        };
        let at = rect.min + vec2(Self::LEFT, Self::pad());
        let first_line = self.title.rows.first().map_or(0.0, |row| row.rect.center().y);
        painter.text(pos2(rect.left() + 21.0, at.y + first_line), Align2::CENTER_CENTER, icon, font::icon(18.0), p.tone(tone));
        painter.galley(at, self.title.clone(), styled::with(Element::Toast, p).text(p.text_strong));
        if let Some(body) = &self.body {
            painter.galley(at + vec2(0.0, self.title.size().y + 2.0), body.clone(), p.text_dim);
        }
    }
}

/// Where the notifications' window goes, and whether the newest one is at its
/// bottom.  `anchor` is the status window, while it is visible.
fn place(at: NoticePlace, size: Vec2, anchor: Option<Rect>, screen: Option<Rect>) -> (Pos2, bool) {
    let gap = metrics::gap(7.0);
    if let (NoticePlace::StatusWindow, Some(anchor)) = (at, anchor) {
        // Stacked above the status window, the newest one closest; below it
        // where there is no room above.
        let mut pos = pos2(anchor.left() - MARGIN, anchor.top() - size.y + MARGIN);
        let Some(screen) = screen else { return (pos, true) };
        let above = pos.y + MARGIN >= screen.top();
        if !above {
            pos.y = anchor.bottom() + gap - MARGIN;
        }
        pos.x = pos.x.min(screen.right() - size.x).max(screen.left());
        return (pos, above);
    }
    // Without its window, where Windows shows its own.
    let screen = screen.unwrap_or(Rect::from_min_size(Pos2::ZERO, size));
    let right = !matches!(at, NoticePlace::TopLeft | NoticePlace::BottomLeft);
    let bottom = !matches!(at, NoticePlace::TopLeft | NoticePlace::TopRight);
    let x = if right { screen.right() - size.x } else { screen.left() };
    let y = if bottom { screen.bottom() - size.y } else { screen.top() };
    (pos2(x, y), bottom)
}

impl Toasts {
    /// The titles of the notices there are.
    #[cfg(test)]
    pub fn titles(&self) -> Vec<&str> {
        self.items.iter().map(|toast| toast.notice.title.as_str()).collect()
    }

    /// Show a notification.  Returns whether it is a new one, not the last
    /// one again.
    pub fn push(&mut self, notice: Notice, settings: &Notices, now: f64) -> bool {
        if let Some(last) = self.items.last() {
            if last.notice.title == notice.title && last.notice.body == notice.body && now - last.born < 3.0 {
                return false;
            }
        }
        self.next_id += 1;
        self.items.push(Toast { id: self.next_id, notice, born: now, closing: None, background: BackgroundCache::default() });
        let open = self.items.iter().filter(|t| t.closing.is_none()).count();
        for oldest in self.items.iter_mut().filter(|t| t.closing.is_none()).take(open.saturating_sub(settings.most as usize)) {
            oldest.closing = Some(now);
        }
        true
    }

    /// Draw them inside `screen`.  `anchor` is the status window, while it is
    /// visible.
    pub fn show(&mut self, ctx: &egui::Context, prefs: &Prefs, anchor: Option<Rect>, screen: Option<Rect>, now: f64) {
        self.items.retain(|t| t.closing.is_none_or(|c| now - c < 0.25));
        if self.items.is_empty() {
            // The window closes now; the next one is a new window.
            self.shown = false;
            return;
        }
        let settings = &prefs.notices;
        let width = match (settings.place, anchor) {
            // As wide as the status window.
            (NoticePlace::StatusWindow, Some(anchor)) => anchor.width().max(styled::of(Element::Toast).size(font::grown(MIN_WIDTH))),
            _ => styled::of(Element::Toast).size(font::grown(CORNER_WIDTH)),
        };
        let skin = prefs.surfaces.notifications.then_some(&prefs.skin);
        let colors = |background: &BackgroundCache| match skin {
            Some(skin) => Ink::new(skin, background, &prefs.look).palette(&prefs.look),
            None => palette(),
        };
        let texts: Vec<(Palette, ToastText)> = self
            .items
            .iter()
            .map(|t| {
                let p = colors(&t.background);
                let text = ToastText::new(ctx, &t.notice, width, &p);
                (p, text)
            })
            .collect();
        let gap = metrics::gap(7.0);
        let stack = texts.iter().map(|(_, t)| t.height() + gap).sum::<f32>();
        let size = vec2(width, stack) + Vec2::splat(2.0 * MARGIN);
        let (pos, newest_last) = place(settings.place, size, anchor, screen);
        let builder = platform::popup_builder(TITLE, false).with_position(pos).with_inner_size(size);
        let (items, shown) = (&mut self.items, &mut self.shown);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("openvrx-toasts"), builder, |ctx, _| {
            crate::tour::collect(ctx);
            if !std::mem::replace(shown, true) {
                platform::show_popup(TITLE, false);
            }
            egui::CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                let mut y = if newest_last { MARGIN } else { MARGIN + stack };
                for (toast, (p, text)) in items.iter_mut().zip(&texts) {
                    let lasts = settings.duration(toast.notice.tone);
                    let age = now - toast.born;
                    let style = styled::with(Element::Toast, p);
                    let (come, go) = (f64::from(style.duration(0.25)), f64::from(style.duration(0.22)));
                    let t_in = if come <= 0.0 { 1.0 } else { easing::out_cubic((age / come) as f32) };
                    let t_out = toast.closing.map(|c| if go <= 0.0 { 0.0 } else { 1.0 - easing::out_cubic(((now - c) / go) as f32) }).unwrap_or(1.0);
                    let vis = (t_in * t_out).clamp(0.0, 1.0);
                    if !newest_last {
                        y -= text.height() + gap;
                    }
                    // They rise out of the status window and sink back in.
                    let slide = (1.0 - vis) * if newest_last { 14.0 } else { -14.0 };
                    let rect = Rect::from_min_size(pos2(MARGIN, y + slide), vec2(text.width, text.height()));
                    let response = ui.interact(rect, Id::new(("toast", toast.id)), Sense::click());
                    let mut painter = ui.painter().clone();
                    painter.multiply_opacity(vis);
                    let radius = style.corner(12);
                    // The window has MARGIN points around the notifications for this.
                    let shadow = style.shadow(egui::epaint::Shadow::NONE);
                    if shadow.blur > 0 {
                        painter.add(shadow.as_shape(rect, radius));
                    }
                    match skin {
                        Some(s) => {
                            skin::paint_background(&painter, rect, radius, &s.background, &mut toast.background, now, !palette().is_light());
                            skin::paint_border(&painter, rect, radius, &s.border);
                        }
                        None => {
                            let stroke = Stroke::new(style.border_width(1.0), style.border(p.stroke_hi));
                            painter.rect(rect, radius, style.fill(p.surface_top), stroke, StrokeKind::Inside);
                        }
                    }
                    text.paint(&painter, rect, toast.notice.tone, p);
                    if response.clicked() && toast.closing.is_none() {
                        toast.closing = Some(now);
                    }
                    if response.hovered() && toast.closing.is_none() {
                        toast.born = toast.born.max(now - lasts + 1.5);
                    }
                    if toast.closing.is_none() && age > lasts {
                        toast.closing = Some(now);
                    }
                    if newest_last {
                        y += text.height() + gap;
                    }
                }
            });
        });
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::theme;

    use super::*;

    #[test]
    fn notifications_show_their_whole_message() {
        let ctx = egui::Context::default();
        theme::install_look(&ctx, &Prefs::default().appearance());
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        // The longest messages: an exit reason with the log's path, and advice.
        let log = r"C:\Users\someone with a long name\AppData\Local\OpenVRX\logs\openvrxd.log";
        let notices = [
            Notice::new(Tone::Bad, "The runtime stopped unexpectedly", format!("It exited with code -1073741819. Its log is at {log}.")),
            Notice::new(
                Tone::Bad,
                "The runtime didn't respond",
                "It was started but never accepted connections. See Settings → Developer for its log.",
            ),
            Notice::new(Tone::Warn, "VIVE Tracker 3.0 (simulated, left foot) lost tracking", "Check that it is in view of the base stations."),
            Notice::new(Tone::Ok, "Room setup saved", ""),
        ];
        for (notice, width) in notices.iter().flat_map(|n| [(n, MIN_WIDTH), (n, 344.0)]) {
            let text = ToastText::new(&ctx, notice, width, &palette());
            for galley in [Some(&text.title), text.body.as_ref()].into_iter().flatten() {
                assert!(!galley.elided, "cut off: {:?}", galley.text());
                assert!(galley.size().x <= width - ToastText::LEFT - ToastText::RIGHT + 0.5, "too wide: {:?}", galley.text());
            }
            let lines = text.title.size().y + text.body.as_ref().map_or(0.0, |b| b.size().y);
            assert!(text.height() >= lines + 2.0 * ToastText::pad());
        }
    }

    const SCREEN: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1920.0, 1040.0) };

    #[test]
    fn they_stay_on_the_screen_wherever_they_are_put() {
        let size = vec2(330.0, 200.0);
        let windows =
            [pos2(800.0, 500.0), pos2(10.0, 5.0), pos2(1700.0, 900.0), pos2(-50.0, 30.0)].map(|at| Some(Rect::from_min_size(at, vec2(310.0, 150.0))));
        for at in NoticePlace::ALL {
            for anchor in windows.into_iter().chain([None]) {
                let (pos, _) = place(at, size, anchor, Some(SCREEN));
                assert!(SCREEN.expand(MARGIN).contains_rect(Rect::from_min_size(pos, size)), "{at:?} with the status window at {anchor:?}: {pos:?}");
            }
        }
        let corner = |at| place(at, size, windows[0], Some(SCREEN));
        assert_eq!(corner(NoticePlace::TopLeft), (pos2(0.0, 0.0), false));
        assert_eq!(corner(NoticePlace::BottomRight), (pos2(1590.0, 840.0), true));
        // With the status window minimized: where Windows has its own.
        assert_eq!(place(NoticePlace::StatusWindow, size, None, Some(SCREEN)), corner(NoticePlace::BottomRight));
    }

    #[test]
    fn they_move_below_the_status_window_where_there_is_no_room_above() {
        let size = vec2(330.0, 200.0);
        let middle = Rect::from_min_size(pos2(800.0, 500.0), vec2(310.0, 150.0));
        let (pos, above) = place(NoticePlace::StatusWindow, size, Some(middle), Some(SCREEN));
        assert!(above && pos.y + size.y - MARGIN <= middle.top());
        let top = middle.translate(vec2(0.0, -450.0));
        let (pos, above) = place(NoticePlace::StatusWindow, size, Some(top), Some(SCREEN));
        assert!(!above && pos.y + MARGIN >= top.bottom());
    }

    #[test]
    fn no_more_than_the_chosen_number_stay_open() {
        let mut toasts = Toasts::default();
        let settings = Notices { most: 2, ..Notices::default() };
        for i in 0..5 {
            assert!(toasts.push(Notice::new(Tone::Info, format!("Number {i}"), ""), &settings, i as f64));
        }
        let open: Vec<&str> = toasts.items.iter().filter(|t| t.closing.is_none()).map(|t| t.notice.title.as_str()).collect();
        assert_eq!(open, ["Number 3", "Number 4"]);
        assert!(!toasts.push(Notice::new(Tone::Info, "Number 4", ""), &settings, 5.0), "the same one again");
    }
}
