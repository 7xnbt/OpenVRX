//! The Settings window: categories on the left (with an "Advanced" switch
//! at the bottom, like SteamVR's), the chosen category on the right.

use egui::{Align, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, RichText, Ui};
use openvrx_brand::elements::{Element, Place, Weight};
use openvrx_brand::motion::easing;
use openvrx_brand::theme::{font, palette, rgb, Tone};
use openvrx_brand::{styled, widgets};

use crate::app::Page;
use crate::pages::{self, PageCtx};
use crate::skin::{self, BackgroundCache, Ink};

/// Space above the first category.
const SIDE_TOP: f32 = 30.0;

/// Settings window state.
pub struct SettingsWindow {
    pub page: Page,
    pub since: f64,
    /// Scroll the page to here, once.
    pub scroll_to: Option<f32>,
    /// The page whose line in the sidebar was last brought into view.
    revealed: Option<Page>,
    /// The status window's background, when the sidebar has it too.
    background: BackgroundCache,
}

impl Default for SettingsWindow {
    fn default() -> Self {
        SettingsWindow { page: Page::General, since: 0.0, scroll_to: None, revealed: None, background: BackgroundCache::default() }
    }
}

impl SettingsWindow {
    /// Switch category.
    pub fn go(&mut self, page: Page, now: f64) {
        if page != self.page {
            self.page = page;
            self.since = now;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
        let p = palette();
        let now = ctx.now;
        if self.page.advanced() && !ctx.prefs.advanced {
            self.page = Page::General;
        }

        let look = ctx.prefs.look.clone();
        let skin = ctx.prefs.surfaces.sidebar.then(|| ctx.prefs.skin.clone());
        let bar = styled::of(Element::Sidebar);
        let side_fill = bar.fill(p.bg1);
        let side = match &skin {
            Some(skin) => Ink::over(rgb(side_fill).to_linear(), skin, &self.background, &look).palette(&look),
            None if bar.has_fill() => Ink::solid(side_fill, &look).palette(&look),
            None => p,
        };

        let panel = match bar.place(Place::Start) {
            Place::End => egui::SidePanel::right("settings-nav"),
            _ => egui::SidePanel::left("settings-nav"),
        };
        panel
            .exact_width(bar.size(font::grown(208.0)).round())
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(side_fill))
            .show_inside(ui, |ui| {
                if let Some(skin) = &skin {
                    let (painter, rect) = (ui.painter(), ui.max_rect());
                    skin::paint_background(painter, rect, CornerRadius::ZERO, &skin.background, &mut self.background, now, !p.is_light());
                }
                egui::TopBottomPanel::bottom("settings-advanced")
                    .frame(Frame::new().inner_margin(Margin { left: 20, right: 20, top: 8, bottom: 20 }))
                    .show_separator_line(false)
                    .show_animated_inside(ui, styled::of(Element::NavAdvanced).shown(), |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.label(RichText::new("Advanced settings").font(font::regular(13.0)).color(side.text_dim));
                        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                            if widgets::segmented(ui, "advanced", &mut ctx.prefs.advanced, &[(false, "Hide"), (true, "Show")]).changed() {
                                ctx.actions.push(crate::app::AppAction::SavePrefs);
                            }
                        });
                    });
                egui::ScrollArea::vertical().id_salt("settings-pages").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(SIDE_TOP);
                    for page in Page::ALL {
                        if page.advanced() && !ctx.prefs.advanced {
                            continue;
                        }
                        let item = widgets::nav_item_in(ui, &side, page.icon(), page.title(), self.page == page, None);
                        // Opened from elsewhere, it may be below the others.
                        if self.page == page && self.revealed != Some(page) {
                            item.scroll_to_me(None);
                            self.revealed = Some(page);
                        }
                        if item.clicked() {
                            self.go(page, now);
                            ctx.prefs.last_category = page.key().to_owned();
                        }
                    }
                });
            });

        // The right margin belongs to the scroll bar.
        let margin = Margin { left: 34, right: 10, top: 20, bottom: 0 };
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg0).inner_margin(margin)).show_inside(ui, |ui| {
            let page = self.page;
            let width = (ui.available_width() - 24.0).max(200.0);
            ui.scope(|ui| {
                ui.set_max_width(width);
                header(page, ui, ctx);
            });
            ui.add_space(6.0);
            let change = styled::of(Element::PageChange).duration(0.28);
            let t = if change <= 0.0 { 1.0 } else { easing::out_cubic(((now - self.since) / f64::from(change)).clamp(0.0, 1.0) as f32) };
            if t < 1.0 {
                ui.ctx().request_repaint();
            }
            let height = ui.available_height();
            let mut area = egui::ScrollArea::vertical().id_salt(("settings-page", page.key())).auto_shrink([false, false]);
            if let Some(down) = self.scroll_to.take() {
                area = area.vertical_scroll_offset(down);
            }
            area.show(ui, |ui| {
                ui.set_max_width(width);
                ui.multiply_opacity(t);
                ui.add_space((1.0 - t) * 10.0);
                pages::show(page, ui, ctx, height);
                ui.add_space(24.0);
            });
        });
    }
}

/// The page's title, with its buttons beside it or, where they don't fit,
/// below it.
fn header(page: Page, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let (title_style, sub_style) = (styled::of(Element::PageTitle), styled::of(Element::PageSubtitle));
    let (title, subtitle) = (title_style.font(Weight::Semibold, 18.0), font::regular(sub_style.text_size(12.5)));
    let width_of = |text: &str, font: FontId| ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size().x);
    let sub_w = if sub_style.shown() { width_of(page.subtitle(), subtitle.clone()) } else { 0.0 };
    let text_w = width_of(page.title(), title.clone()).max(sub_w);
    let row_w = ui.available_width();
    let fits = |buttons_w: f32| text_w + 24.0 + buttons_w <= row_w;
    // The buttons' width comes from the last time they were drawn.
    let id = Id::new(("settings-header", page.key(), font::scale().to_bits()));
    let last_w: Option<f32> = ui.data(|d| d.get_temp(id));
    let beside = last_w.is_none_or(fits);
    let mut buttons_w = 0.0;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(page.title()).font(title).color(title_style.text(p.text_strong)));
                if ctx.state.config.pending() {
                    widgets::status_pill(ui, "Saving…", Tone::Info, true);
                }
            });
            if sub_style.shown() {
                ui.label(RichText::new(page.subtitle()).font(subtitle).color(sub_style.text(p.text_dim)));
            }
        });
        if beside {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                buttons_w = ui.scope(|ui| pages::header_actions(page, ui, ctx)).response.rect.width();
            });
        }
    });
    if !beside {
        ui.add_space(8.0);
        buttons_w = ui.horizontal_wrapped(|ui| pages::header_actions(page, ui, ctx)).response.rect.width();
    }
    ui.data_mut(|d| d.insert_temp(id, buttons_w));
    if fits(buttons_w) != beside {
        ui.ctx().request_discard("settings header measured");
    }
}
