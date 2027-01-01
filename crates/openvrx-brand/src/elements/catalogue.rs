//! Every element that can be styled, and the styles of all of them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Prop, Style};

/// Where an element is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Area {
    /// The settings window and its pages, and what every window has.
    App,
    /// The status window, its menus, notifications and the other windows.
    Windows,
    /// The dashboard in the headset.
    Dashboard,
}

impl Area {
    /// Every area, in the order to show them.
    pub const ALL: [Area; 3] = [Area::App, Area::Windows, Area::Dashboard];

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            Area::App => "Settings and controls",
            Area::Windows => "Status window and other windows",
            Area::Dashboard => "Dashboard in the headset",
        }
    }
}

/// What is known about an element.
#[derive(Debug)]
pub struct Info {
    /// Its name in files.
    pub key: &'static str,
    /// Where it is.
    pub area: Area,
    /// The heading it is listed under.
    pub group: &'static str,
    /// Name for people.
    pub name: &'static str,
    /// What and where it is, for people.
    pub detail: &'static str,
    /// Words it is found by besides its name and detail.
    pub words: &'static str,
    /// What its drawing code follows.
    pub props: &'static [Prop],
    /// The numbers it has in the stock look, for those props that have one:
    /// points for corners, borders and text, 1 for sizes.
    pub stock: &'static [(Prop, f32)],
}

impl Info {
    /// The stock number of `prop`: from [`Info::stock`], or what a
    /// multiplier or an opacity is when nothing changes it.
    pub fn stock(&self, prop: Prop) -> f32 {
        self.stock.iter().find(|(p, _)| *p == prop).map_or(
            match prop {
                Prop::Size | Prop::Padding | Prop::Spacing | Prop::Opacity | Prop::Motion => 1.0,
                _ => 0.0,
            },
            |(_, v)| *v,
        )
    }
}

macro_rules! catalogue {
    ($(
        $id:ident = $key:literal, $area:ident, $group:literal, $name:literal, $detail:literal, $words:literal,
        [$($prop:ident),* $(,)?], [$($sprop:ident = $sval:expr),* $(,)?];
    )*) => {
        /// An element that can be styled on its own.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Element { $(#[doc = $name] $id),* }

        pub(super) const INFOS: &[Info] = &[$(Info {
            key: $key,
            area: Area::$area,
            group: $group,
            name: $name,
            detail: $detail,
            words: $words,
            props: &[$(Prop::$prop),*],
            stock: &[$((Prop::$sprop, $sval)),*],
        }),*];

        impl Element {
            /// Every element, in the order to show them.
            pub const ALL: &'static [Element] = &[$(Element::$id),*];
        }
    };
}

catalogue! {
    // ---- Settings and controls ------------------------------------------------
    Background = "background", App, "Window", "Window background",
        "Behind everything in every window", "backdrop page", [Fill], [];
    BodyText = "body_text", App, "Window", "Body text",
        "Text that has no color of its own", "words labels letters", [Text, TextSize], [TextSize = 14.0];
    Links = "links", App, "Window", "Links", "Text that opens something", "hyperlink url", [Text], [];
    Selection = "selection", App, "Window", "Selected text",
        "The background of selected text, and the text cursor", "highlight caret cursor", [Fill, Accent], [];
    Popups = "popups", App, "Window", "Pop-ups and tooltips",
        "Hints, drop-down lists and menus inside a window", "tooltip hint dropdown combo popup",
        [Fill, Border, BorderWidth, Corner, Shadow], [BorderWidth = 1.0, Corner = 10.0, Shadow = 20.0];
    Scrollbar = "scrollbar", App, "Window", "Scroll bars", "Beside what is taller than its window", "scroll bar",
        [Size], [];
    Focus = "focus", App, "Window", "Keyboard focus", "The ring around what the keyboard is on", "tab outline ring",
        [Accent, BorderWidth], [BorderWidth = 1.5];

    Sidebar = "sidebar", App, "Sidebar", "Sidebar", "The settings' categories, left or right", "navigation side panel left right",
        [Fill, Size, Place], [];
    NavItem = "nav_item", App, "Sidebar", "Category", "One line in the sidebar", "navigation entry tab selected bar",
        [Fill, Text, Accent, Corner, Size, TextSize, Font, Motion], [TextSize = 15.0];
    NavAdvanced = "nav_advanced", App, "Sidebar", "\u{201C}Advanced settings\u{201D}",
        "The switch at the bottom of the sidebar", "advanced expert hide show", [Hidden], [];

    PageTitle = "page_title", App, "Pages", "Page title", "Above every page of the settings", "heading header",
        [Text, TextSize, Font], [TextSize = 18.0];
    PageSubtitle = "page_subtitle", App, "Pages", "Page subtitle", "The line below the title", "heading header description",
        [Hidden, Text, TextSize], [TextSize = 12.5];
    PageChange = "page_change", App, "Pages", "Page change", "How a page appears", "transition slide fade animation",
        [Motion], [];

    Card = "card", App, "Cards", "Card", "A box of settings that belong together", "panel box group",
        [Fill, Border, BorderWidth, Corner, Shadow, Padding, Spacing], [BorderWidth = 1.0, Corner = 14.0];
    CardTitle = "card_title", App, "Cards", "Card title", "The name of a card", "heading",
        [Text, TextSize, Font], [TextSize = 15.0];
    CardSubtitle = "card_subtitle", App, "Cards", "Card subtitle", "The line below a card's name", "description detail",
        [Hidden, Text, TextSize], [TextSize = 12.5];
    CardIcon = "card_icon", App, "Cards", "Card icon", "The picture beside a card's name", "badge symbol glyph",
        [Hidden, Fill, Accent, Corner, Size], [Corner = 8.0];
    Section = "section", App, "Cards", "Section heading", "A heading between cards", "title heading",
        [Text, TextSize, Font], [TextSize = 15.0];
    SettingRow = "setting_row", App, "Cards", "Setting", "A setting's name beside its control", "row line label",
        [Text, TextSize, Spacing], [TextSize = 14.0];
    SettingDetail = "setting_detail", App, "Cards", "Setting explanation", "The text below a setting",
        "description help hint", [Hidden, Text, TextSize], [TextSize = 12.5];
    Callout = "callout", App, "Cards", "Note", "A colored box with something to know", "callout hint warning info",
        [Text, BorderWidth, Corner, Padding], [BorderWidth = 1.0, Corner = 10.0];
    EmptyState = "empty_state", App, "Cards", "Empty list", "What a list shows while nothing is in it", "placeholder nothing",
        [Text, Accent, Size], [];

    ButtonPrimary = "button_primary", App, "Buttons", "Main button", "The most important action of a view",
        "primary accent filled", [Fill, Text, Border, BorderWidth, Corner, Shadow, Size, Padding, TextSize, Font, Motion],
        [Corner = 10.0, TextSize = 14.0];
    ButtonSecondary = "button_secondary", App, "Buttons", "Button", "Most buttons", "secondary bordered",
        [Fill, Text, Border, BorderWidth, Corner, Shadow, Size, Padding, TextSize, Font, Motion],
        [BorderWidth = 1.0, Corner = 10.0, TextSize = 14.0];
    ButtonGhost = "button_ghost", App, "Buttons", "Quiet button", "Buttons without a box, such as icons and \u{201C}Reset\u{201D}",
        "ghost icon text flat", [Fill, Text, Border, BorderWidth, Corner, Size, Padding, TextSize, Font, Motion],
        [Corner = 10.0, TextSize = 14.0];
    ButtonDanger = "button_danger", App, "Buttons", "Danger button", "Actions that delete or stop something",
        "delete remove red destructive", [Fill, Text, Border, BorderWidth, Corner, Shadow, Size, Padding, TextSize, Font, Motion],
        [BorderWidth = 1.0, Corner = 10.0, TextSize = 14.0];

    Switch = "switch", App, "Controls", "On/off switch", "\u{201C}Off | On\u{201D} choices", "toggle checkbox",
        [Fill, Accent, Text, Border, BorderWidth, Corner, Size, TextSize, Motion], [BorderWidth = 1.0, Corner = 10.0, TextSize = 13.0];
    Segmented = "segmented", App, "Controls", "Choice of a few", "Two to five choices side by side", "segmented tabs options",
        [Fill, Accent, Text, Border, BorderWidth, Corner, Size, TextSize, Motion], [BorderWidth = 1.0, Corner = 10.0, TextSize = 13.0];
    Chips = "chips", App, "Controls", "Choice chips", "Choices that wrap onto the next line", "chips tags sections",
        [Fill, Accent, Text, Border, BorderWidth, Corner, Size, TextSize, Spacing, Motion],
        [BorderWidth = 1.0, Corner = 8.0, TextSize = 13.0];
    Slider = "slider", App, "Controls", "Slider", "A value between two ends", "range drag handle track",
        [Fill, Accent, Text, Border, Corner, Size, TextSize, Motion], [TextSize = 11.5];
    Field = "field", App, "Controls", "Text boxes and lists", "Where something is typed or picked from a list",
        "input text box edit dropdown combo", [Fill, Text, Border, Corner, Size], [Corner = 8.0];

    Pill = "pill", App, "Labels and data", "Label", "Small rounded labels such as \u{201C}Saving\u{2026}\u{201D}",
        "pill badge tag status", [Corner, Size, TextSize, Font, Opacity], [TextSize = 12.0];
    StatusDot = "status_dot", App, "Labels and data", "Status dot", "The dot of a label that is live", "pulse blink",
        [Size, Motion], [];
    Meter = "meter", App, "Labels and data", "Meter", "Bars that fill up, such as batteries", "progress bar battery level",
        [Fill, Corner, Size], [];
    Chart = "chart", App, "Labels and data", "Chart", "Small graphs", "plot graph line timing",
        [Fill, Text, Corner, BorderWidth, TextSize], [Corner = 10.0, BorderWidth = 1.7, TextSize = 10.5];
    Spinner = "spinner", App, "Labels and data", "Spinner", "Something is busy", "loading busy wait",
        [Fill, Accent, Size, Motion], [];

    // ---- Status window and other windows --------------------------------------
    StatusTitle = "status_title", Windows, "Status window", "Title",
        "The status window's name; colors and the rest are under \u{201C}Status window\u{201D}", "name heading",
        [TextSize, Font], [TextSize = 12.0];
    StatusStart = "status_start", Windows, "Status window", "\u{201C}Start\u{201D} button",
        "In the status window while the runtime is stopped", "button run", [Fill, Text, Corner, Font], [Corner = 8.0];
    Menu = "menu", Windows, "Menus", "Menu", "The status window's menus", "context dropdown list",
        [Fill, Text, Accent, Border, BorderWidth, Corner, Shadow, TextSize], [BorderWidth = 1.0, Corner = 8.0, Shadow = 14.0, TextSize = 12.0];
    MenuNote = "menu_note", Windows, "Menus", "Menu note", "Why an entry is greyed out", "reason hint tooltip",
        [Fill, Text, TextSize], [TextSize = 12.0];
    Toast = "toast", Windows, "Notifications", "Notification",
        "Its box; place, time and sound are under \u{201C}Notifications\u{201D}", "toast popup message",
        [Fill, Text, Border, BorderWidth, Corner, Shadow, Size, TextSize, Motion], [BorderWidth = 1.0, Corner = 12.0, TextSize = 13.3];
    Splash = "splash", Windows, "Status window", "Startup animation", "The logo when OpenVRX starts", "start-up splash boot intro",
        [Motion], [];

    // ---- Dashboard in the headset ---------------------------------------------
    DashPanel = "dash_panel", Dashboard, "Panels", "Panel", "The large panel and the pages on it", "background window",
        [Fill, Border, BorderWidth, Corner], [BorderWidth = 1.5, Corner = 20.0];
    DashHeader = "dash_header", Dashboard, "Panels", "Status line", "The top of the panel: title, batteries and the time",
        "header clock battery title", [Text, TextSize], [TextSize = 19.0];
    DashBar = "dash_bar", Dashboard, "Bar", "Bar", "The row of buttons below the panel", "toolbar dock",
        [Fill, Border, BorderWidth, Corner], [BorderWidth = 1.5];
    DashBarButton = "dash_bar_button", Dashboard, "Bar", "Bar button", "Library, Desktop, Settings and the rest",
        "round icon button", [Fill, Accent, Text], [];
    DashButton = "dash_button", Dashboard, "Pages", "Button", "Buttons on the pages", "action",
        [Fill, Text, Corner], [Corner = 12.0];
    DashControl = "dash_control", Dashboard, "Pages", "Switches and sliders", "What settings are changed with",
        "switch slider toggle", [Fill, Accent], [];
    DashTile = "dash_tile", Dashboard, "Pages", "Library tile", "One application in the library", "game app picture",
        [Text, Border, BorderWidth, Corner], [Corner = 12.0];
    DashPopover = "dash_popover", Dashboard, "Bar", "Menu", "What opens from the bar, such as the power menu",
        "popover power volume", [Fill, Border, BorderWidth, Corner], [BorderWidth = 1.5, Corner = 20.0];
    DashKeyboard = "dash_keyboard", Dashboard, "Keyboard", "Keyboard", "Behind the keys", "typing",
        [Fill, Corner], [Corner = 20.0];
    DashKey = "dash_key", Dashboard, "Keyboard", "Key", "One key", "letter button",
        [Fill, Text, Corner, TextSize], [Corner = 9.0, TextSize = 20.0];
    DashNotice = "dash_notice", Dashboard, "Panels", "Notice", "Messages such as a low battery", "toast notification message",
        [Fill, Text, Border, Corner], [Corner = 18.0];
    DashBeam = "dash_beam", Dashboard, "Pointer", "Beam", "From the controller to what it points at", "laser ray pointer",
        [Accent, Size, Opacity], [];
    DashCursor = "dash_cursor", Dashboard, "Pointer", "Cursor", "The dot where the beam meets a panel", "dot point",
        [Accent, Size], [];
}

impl Element {
    /// What is known about it.
    pub fn info(self) -> &'static Info {
        &INFOS[self as usize]
    }

    /// The element with this name in files.
    pub fn from_key(key: &str) -> Option<Element> {
        Element::ALL.iter().copied().find(|e| e.info().key == key)
    }
}

/// The styles of every element that differs from the look, by its name in
/// files.  Names this version doesn't know are kept, so that a file written
/// by a newer one loses nothing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Elements(BTreeMap<String, Style>);

impl Elements {
    /// Whether every element is as the look has it.
    pub fn is_empty(&self) -> bool {
        self.0.values().all(Style::is_stock)
    }

    /// The style of an element.
    pub fn get(&self, element: Element) -> Style {
        self.0.get(element.info().key).copied().unwrap_or_default()
    }

    /// Change the style of an element; the look's is the same as none.
    pub fn set(&mut self, element: Element, style: Style) {
        let style = style.only_for(element);
        if style.is_stock() {
            self.0.remove(element.info().key);
        } else {
            self.0.insert(element.info().key.to_owned(), style);
        }
    }

    /// Change one element with a closure.
    pub fn edit(&mut self, element: Element, change: impl FnOnce(&mut Style)) {
        let mut style = self.get(element);
        change(&mut style);
        self.set(element, style);
    }

    /// Let elements come from the look again: those of which `which` says so.
    pub fn reset(&mut self, which: impl Fn(Element) -> bool) {
        self.0.retain(|key, _| Element::from_key(key).is_none_or(|e| !which(e)));
    }

    /// The elements that differ from the look.
    pub fn changed(&self) -> impl Iterator<Item = Element> + '_ {
        Element::ALL.iter().copied().filter(|e| !self.get(*e).is_stock())
    }

    /// Bring every number into its range and drop what an element doesn't
    /// follow.  Names this version doesn't know stay as they are.
    pub fn sanitize(&mut self) {
        for (key, style) in &mut self.0 {
            style.sanitize();
            if let Some(element) = Element::from_key(key) {
                *style = style.only_for(element);
            }
        }
        self.0.retain(|_, style| !style.is_stock());
    }

    /// Names in the file that this version doesn't know.
    pub fn unknown(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str).filter(|key| Element::from_key(key).is_none())
    }
}
