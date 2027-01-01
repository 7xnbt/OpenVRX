//! The Settings window: a search and the categories on the left (with an
//! "Advanced" switch at the bottom, like SteamVR's), the chosen category on
//! the right.

use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Ui};
use openvrx_brand::elements::{Element, Place, Weight};
use openvrx_brand::motion::easing;
use openvrx_brand::theme::{self, font, palette, rgb, with_alpha, Palette, Tone};
use openvrx_brand::widgets::spot::{Search, Spot};
use openvrx_brand::{icons, motion, styled, widgets};

use crate::app::{AppAction, Page};
use crate::pages::find::{self, Hit};
use crate::pages::{self, PageCtx};
use crate::skin::{self, BackgroundCache, Ink};

/// Space above the search field, and above the first category.
const SIDE_TOP: f32 = 18.0;
const LIST_TOP: f32 = 10.0;

/// Settings window state.
pub struct SettingsWindow {
    pub page: Page,
    pub since: f64,
    /// Scroll the page to here, once.
    pub scroll_to: Option<f32>,
    /// The page whose line in the sidebar was last brought into view, and how
    /// high the part with these lines was then.
    revealed: Option<(Page, f32)>,
    /// The status window's background, when the sidebar has it too.
    background: BackgroundCache,
    /// What is searched for.  The hits stand where the categories are.
    pub search: String,
    /// What was opened last from the hits.
    opened: Option<Hit>,
    /// Where on the page it is, until it was shown.
    spot: Option<Spot>,
    /// Nothing had the keyboard in the last frame.
    idle: bool,
}

impl Default for SettingsWindow {
    fn default() -> Self {
        SettingsWindow {
            page: Page::General,
            since: 0.0,
            scroll_to: None,
            revealed: None,
            background: BackgroundCache::default(),
            search: String::new(),
            opened: None,
            spot: None,
            idle: true,
        }
    }
}

impl SettingsWindow {
    /// Switch category.
    pub fn go(&mut self, page: Page, now: f64) {
        if page != self.page {
            self.page = page;
            self.since = now;
            self.spot = None;
        }
    }

    /// Open the page of something that was found, at its place.
    pub fn open(&mut self, hit: Hit, ctx: &mut PageCtx<'_>) {
        let advanced = ctx.prefs.advanced;
        let spot = hit.prepare(ctx);
        if ctx.prefs.advanced != advanced {
            ctx.actions.push(AppAction::SavePrefs);
        }
        self.go(hit.page, ctx.now);
        ctx.prefs.last_category = hit.page.key().to_owned();
        (self.spot, self.opened) = (spot, Some(hit));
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
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(SIDE_TOP);
                let first = self.search_field(ui, &side);
                if !self.search.trim().is_empty() {
                    self.hits(ui, ctx, &side, first);
                    return;
                }
                egui::ScrollArea::vertical().id_salt("settings-pages").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(LIST_TOP);
                    let height = ui.clip_rect().height();
                    for page in Page::ALL {
                        if page.advanced() && !ctx.prefs.advanced {
                            continue;
                        }
                        let item = widgets::nav_item_in(ui, &side, (page.icon(), Some(page.place())), page.title(), self.page == page, None);
                        // Opened from elsewhere, it may be below the others.  A new
                        // window only knows its size after its first frame.
                        if self.page == page && self.revealed != Some((page, height)) {
                            item.scroll_to_me(None);
                            self.revealed = Some((page, height));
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
                match self.spot.take() {
                    None => pages::show(page, ui, ctx, height),
                    Some(spot) => match spot.show(ui, |ui| pages::show(page, ui, ctx, height)) {
                        Search::Going(spot) => self.spot = Some(spot),
                        Search::Over => {}
                        Search::Missing => self.missing(ctx),
                    },
                }
                ui.add_space(24.0);
            });
        });
        self.idle = ui.memory(|m| m.focused()).is_none();
    }

    /// Whether the page is still led to a place, and whether the place was
    /// drawn already or is the page as a whole.
    #[cfg(test)]
    pub fn leads(&self) -> bool {
        self.spot.is_some()
    }

    #[cfg(test)]
    pub fn is_there(&self) -> bool {
        self.spot.is_none_or(|spot| spot.is_reached())
    }

    /// Say that what was opened isn't on its page.  Without the runtime the
    /// page itself says why.
    fn missing(&self, ctx: &mut PageCtx<'_>) {
        if let Some(hit) = self.opened.filter(|_| ctx.model.connected()) {
            let title = format!("“{}” isn't on the page at the moment", hit.title());
            ctx.notify(Tone::Info, title, "It shows up once what it belongs to is there: a device, a play area or another setting.");
        }
    }

    /// The field above the categories.  True when the first hit is to be
    /// opened.
    fn search_field(&mut self, ui: &mut Ui, side: &Palette) -> bool {
        const BUTTON: f32 = 26.0;
        ui.scope(|ui| {
            // On the sidebar's own background.
            let mut visuals = theme::visuals(side);
            visuals.override_text_color = Some(side.text);
            ui.style_mut().visuals = visuals;
            let id = Id::new("settings-search");
            let field = widgets::text_field(&mut self.search, RichText::new("Search settings").color(side.text_dim)).id(id);
            let field = field.margin(Margin { left: 32, right: BUTTON as i8 + 4, top: 5, bottom: 5 });
            let row = ui.horizontal(|ui| {
                ui.add_space(14.0);
                let width = ui.available_width() - 14.0;
                ui.add(field.desired_width(width - 36.0 - BUTTON))
            });
            let response = row.inner;
            // The field says where its text is, without the margins.
            let rect = Rect::from_min_max(response.rect.min - vec2(32.0, 0.0), response.rect.max + vec2(BUTTON + 4.0, 0.0));
            ui.painter().text(rect.left_center() + vec2(17.0, 0.0), Align2::CENTER_CENTER, icons::MAGNIFYING_GLASS, font::icon(15.0), side.text_dim);
            let escape = ui.input(|i| i.key_pressed(Key::Escape)) && (response.lost_focus() || self.idle) && !ui.memory(|m| m.any_popup_open());
            let mut clear = escape;
            if !self.search.is_empty() {
                let area = Rect::from_center_size(pos2(rect.right() - 4.0 - BUTTON * 0.5, rect.center().y), vec2(BUTTON, BUTTON));
                let button = ui.interact(area, id.with("clear"), Sense::click()).on_hover_text("Show all categories again");
                button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear the search"));
                let color = if button.hovered() || button.has_focus() { side.text_strong } else { side.text_dim };
                ui.painter().text(area.center(), Align2::CENTER_CENTER, icons::X, font::icon(13.0), color);
                clear |= button.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            }
            if clear {
                self.search.clear();
            }
            if response.changed() || clear {
                self.opened = None;
                self.revealed = None;
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
                response.request_focus();
            }
            response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        })
        .inner
    }

    /// What was found, in place of the categories.  `first` opens the first.
    fn hits(&mut self, ui: &mut Ui, ctx: &mut PageCtx<'_>, side: &Palette, first: bool) {
        let hits = find::found(&self.search);
        let mut open = hits.first().copied().filter(|_| first);
        egui::ScrollArea::vertical().id_salt(("settings-hits", &self.search)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(LIST_TOP);
            if hits.is_empty() {
                Frame::new().inner_margin(Margin::symmetric(20, 8)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.add(egui::Label::new(RichText::new("No setting is called that").font(font::semibold(14.0)).color(side.text_strong)).wrap());
                    let hint = RichText::new("Try another word, like “battery” or “sound”.").font(font::regular(12.5)).color(side.text_dim);
                    ui.add(egui::Label::new(hint).wrap());
                });
            }
            for hit in hits {
                if hit_line(ui, side, &hit, self.opened == Some(hit), !ctx.prefs.advanced) {
                    open = Some(hit);
                }
            }
            ui.add_space(LIST_TOP);
        });
        if let Some(hit) = open {
            self.open(hit, ctx);
        }
    }
}

/// Something that was found: its title with the place it is at below.  True
/// when it is clicked.
fn hit_line(ui: &mut Ui, side: &Palette, hit: &Hit, chosen: bool, hidden: bool) -> bool {
    let s = styled::with(Element::NavItem, side);
    let width = ui.available_width();
    let text_w = width - 34.0;
    let title_font = if chosen { s.font(Weight::Semibold, s.text_size(14.0)) } else { s.font(Weight::Regular, s.text_size(14.0)) };
    let title = ui.fonts(|f| f.layout(hit.title().to_owned(), title_font, s.text(side.text_strong), text_w));
    let place = widgets::elided(ui, &hit.place(hidden), font::regular(12.0), side.text_dim, text_w);
    let cut = place.elided;
    let height = title.size().y + place.size().y + 14.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, hit.title()));
    if ui.is_rect_visible(rect) {
        let hover = motion::bool(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus(), motion::FAST);
        let fill = s.fill(side.surface_hi);
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, if chosen { fill } else { with_alpha(fill, hover * 0.75) });
        if chosen {
            painter.rect_filled(rect.with_max_x(rect.left() + 3.0), CornerRadius::same(1), s.accent(side.accent));
        }
        let top = rect.left_top() + vec2(20.0, 7.0);
        let below = top + vec2(0.0, title.size().y);
        painter.galley(top, title, side.text_strong);
        painter.galley(below, place, side.text_dim);
    }
    let response = if cut { response.on_hover_text(hit.place(hidden)) } else { response };
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The page's title, with its buttons beside it or, where they don't fit,
/// below it.
fn header(page: Page, ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    let (title_style, sub_style) = (styled::of(Element::PageTitle), styled::of(Element::PageSubtitle));
    let (title, subtitle) = (title_style.font(Weight::Semibold, 18.0), font::regular(sub_style.text_size(12.5)));
    let width_of = |text: &str, font: FontId| ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size().x);
    let with_subtitle = sub_style.shown() && !page.subtitle().is_empty();
    let sub_w = if with_subtitle { width_of(page.subtitle(), subtitle.clone()) } else { 0.0 };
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
            if with_subtitle {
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
