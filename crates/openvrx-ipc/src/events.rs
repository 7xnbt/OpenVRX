//! Numbers of the events that programs hear about ([`crate::shared::AppEvent`]).
//!
//! They are OpenVR's `EVREventType`; the OpenXR library translates them.
//! Those from [`OWN`] on are OpenVRX's own, and the library for OpenVR keeps
//! them to itself.

/// First number of OpenVRX's own events.
pub const OWN: u32 = 0x8000_0000;
/// The overlays the pointer can be used on are others now, or want something
/// else of it.  Only the dashboard hears this.
pub const POINTER_TARGETS_CHANGED: u32 = OWN;
/// The headset's own IPD knob or slider was moved, also while the user's
/// IPD override stands in; data: the new distance as an `f32` in metres.
/// Only the dashboard hears this: it shows the distance for a moment.
pub const HEADSET_IPD_CHANGED: u32 = OWN + 1;

/// A device was connected.
pub const DEVICE_ACTIVATED: u32 = 100;
/// A device was disconnected.
pub const DEVICE_DEACTIVATED: u32 = 101;
/// Something about a device changed.
pub const DEVICE_UPDATED: u32 = 102;
/// The user took up a device.
pub const USER_INTERACTION_STARTED: u32 = 103;
/// The user left a device alone.
pub const USER_INTERACTION_ENDED: u32 = 104;
/// The distance between the lenses changed; data: the new one as an `f32` in
/// metres.
pub const IPD_CHANGED: u32 = 105;
/// Another controller is the left or right one.
pub const DEVICE_ROLE_CHANGED: u32 = 108;
/// The views through the lenses changed.
pub const LENS_DISTORTION_CHANGED: u32 = 110;
/// A property changed; data: two words for the container, then its number.
pub const PROPERTY_CHANGED: u32 = 111;

/// The pointer moved over an overlay; data: x and y as `f32`, 0, cursor.
pub const MOUSE_MOVE: u32 = 300;
/// A button went down on an overlay; data: x, y, button, cursor.
pub const MOUSE_BUTTON_DOWN: u32 = 301;
/// A button went up on an overlay; data: x, y, button, cursor.
pub const MOUSE_BUTTON_UP: u32 = 302;
/// The pointer came to an overlay.
pub const FOCUS_ENTER: u32 = 303;
/// The pointer left an overlay.
pub const FOCUS_LEAVE: u32 = 304;
/// The user scrolled in steps; data: x, y as `f32`, 0, viewport scale.
pub const SCROLL_DISCRETE: u32 = 305;
/// The user scrolled smoothly; data as for [`SCROLL_DISCRETE`].
pub const SCROLL_SMOOTH: u32 = 309;

/// Another program draws the world; data: its process, the previous one's.
pub const SCENE_APPLICATION_CHANGED: u32 = 404;
/// Another program gets input; data: its process, the previous one's.
pub const INPUT_FOCUS_CHANGED: u32 = 406;
/// The state of the program that draws the world changed.
pub const SCENE_APPLICATION_STATE_CHANGED: u32 = 412;

/// An overlay can be seen now.
pub const OVERLAY_SHOWN: u32 = 500;
/// An overlay can't be seen any more.
pub const OVERLAY_HIDDEN: u32 = 501;
/// The dashboard was opened.
pub const DASHBOARD_OPENED: u32 = 502;
/// The dashboard was closed.
pub const DASHBOARD_CLOSED: u32 = 503;
/// A program wants a page of the dashboard shown.
pub const DASHBOARD_REQUESTED: u32 = 505;
/// The notices programs have for the user are others now; data: the number
/// of a new one, or 0.  Only the dashboard hears this.
pub const NOTICES_CHANGED: u32 = 507;
/// The picture of an overlay was loaded from its file.
pub const IMAGE_LOADED: u32 = 508;
/// A program wants text from the user.  Only the dashboard hears this.
pub const KEYBOARD_REQUESTED: u32 = 509;
/// The keyboard isn't needed any more.  Only the dashboard hears this.
pub const KEYBOARD_WITHDRAWN: u32 = 510;
/// The picture of an overlay can't be loaded from its file.
pub const IMAGE_FAILED: u32 = 517;
/// A page was added to the dashboard, removed, or got another icon.
pub const DASHBOARD_PAGES_CHANGED: u32 = 518;
/// The user pressed the button that closes a page.
pub const OVERLAY_CLOSED: u32 = 534;
/// An overlay was made.
pub const OVERLAY_CREATED: u32 = 539;
/// An overlay was removed.
pub const OVERLAY_DESTROYED: u32 = 540;
/// An overlay has another name.
pub const OVERLAY_NAME_CHANGED: u32 = 544;

/// A notice is gone; data: two words of user value, then its number.
pub const NOTICE_DESTROYED: u32 = 603;

/// The program should end.
pub const QUIT: u32 = 700;

/// The play area or its boundary changed.
pub const CHAPERONE_DATA_CHANGED: u32 = 800;
/// The room is another one.
pub const CHAPERONE_UNIVERSE_CHANGED: u32 = 801;
/// How the boundary is shown changed.
pub const CHAPERONE_SETTINGS_CHANGED: u32 = 803;
/// The seated origin was moved.
pub const SEATED_ORIGIN_RESET: u32 = 804;
/// A tool changed the room: read it again.
pub const CHAPERONE_FLUSH_CACHE: u32 = 805;
/// The standing origin was moved.
pub const STANDING_ORIGIN_RESET: u32 = 808;

/// A setting of sound changed.
pub const AUDIO_SETTING_CHANGED: u32 = 820;
/// A setting of the cameras changed.
pub const CAMERA_SETTING_CHANGED: u32 = 851;
/// Another look was chosen for a device.
pub const MODEL_SKIN_SETTING_CHANGED: u32 = 853;
/// A setting for saving power changed.
pub const POWER_SETTING_CHANGED: u32 = 855;
/// A setting in the section `steamvr` changed.
pub const STEAMVR_SETTING_CHANGED: u32 = 857;
/// A setting of the lighthouse driver changed.
pub const LIGHTHOUSE_SETTING_CHANGED: u32 = 858;
/// A setting of the `null` driver changed.
pub const NULL_DRIVER_SETTING_CHANGED: u32 = 859;
/// A setting in the section `userinterface` changed.
pub const USER_INTERFACE_SETTING_CHANGED: u32 = 860;
/// A setting of notifications changed.
pub const NOTIFICATION_SETTING_CHANGED: u32 = 861;
/// A setting of the keyboard changed.
pub const KEYBOARD_SETTING_CHANGED: u32 = 862;
/// A setting in the section `perfcheck` changed.
pub const PERFORMANCE_SETTING_CHANGED: u32 = 863;
/// A setting of the dashboard changed.
pub const DASHBOARD_SETTING_CHANGED: u32 = 864;
/// A setting in the section `WebInterface` changed.
pub const WEB_INTERFACE_SETTING_CHANGED: u32 = 865;
/// The role of a tracker changed.
pub const TRACKER_SETTING_CHANGED: u32 = 866;
/// A setting in the section `LastKnown` changed.
pub const LAST_KNOWN_SETTING_CHANGED: u32 = 867;
/// The user doesn't want to see a warning again.
pub const DISMISSED_WARNING_CHANGED: u32 = 868;
/// A setting in the section `GpuSpeed` changed.
pub const GPU_SPEED_SETTING_CHANGED: u32 = 869;
/// A setting of the Windows Mixed Reality driver changed.
pub const WINDOWS_MR_SETTING_CHANGED: u32 = 870;
/// A setting in another section changed.
pub const OTHER_SETTING_CHANGED: u32 = 871;
/// A setting of some other driver changed.
pub const DRIVER_SETTING_CHANGED: u32 = 872;

/// The keyboard closed.  Data of this and the next four: up to seven bytes
/// of text and a zero in two words, two words of user value, and the overlay
/// the text is for.
pub const KEYBOARD_CLOSED: u32 = 1200;
/// The user typed.
pub const KEYBOARD_INPUT: u32 = 1201;
/// The text is finished.
pub const KEYBOARD_DONE: u32 = 1202;
/// The keyboard was opened by some program.
pub const KEYBOARD_OPENED_ANYWHERE: u32 = 1203;
/// The keyboard of some program closed.
pub const KEYBOARD_CLOSED_ANYWHERE: u32 = 1204;

/// The applications that are registered are others now.
pub const APPLICATION_LIST_UPDATED: u32 = 1303;
/// A program connected to the runtime; data: its process.
pub const PROCESS_CONNECTED: u32 = 1306;
/// A program left; data: its process.
pub const PROCESS_DISCONNECTED: u32 = 1307;
