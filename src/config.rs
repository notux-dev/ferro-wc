//! ferro-wc config — suckless style: edit this file, then `cargo build --release`.
//! No runtime parsing, no config language: it is just Rust.

use smithay::input::keyboard::keysyms::*;

// ---- modifier bits (combine with `|`) ------------------------------------
pub const ALT: u8 = 1;
pub const LOGO: u8 = 2;
pub const CTRL: u8 = 4;
pub const SHIFT: u8 = 8;

/// Main modifier. Used for keybinds below and for mouse drag (move/resize).
pub const MODKEY: u8 = ALT;

// ---- look ---------------------------------------------------------------
pub const BORDER_WIDTH: i32 = 3;
pub const BORDER_FOCUS: [f32; 4] = [0.0, 0.0, 0.0, 1.0]; // black, like every other window
pub const BORDER_NORMAL: [f32; 4] = [0.0, 0.0, 0.0, 1.0]; // always black
/// Border of the window the camera is locked onto.
pub const BORDER_LOCKED: [f32; 4] = [0.95, 0.60, 0.10, 1.0]; // amber
/// Borders never get thinner than this on screen, however far you zoom out.
pub const BORDER_MIN_PX: i32 = 2;
/// Halo: a thin outline around a cluster of linked windows (plain line, no glow).
pub const HALO_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// Halo line thickness at 100 % zoom, px (shrinks with the zoom, never below 2).
pub const HALO_WIDTH: i32 = 4;
/// Every window has an invisible halo this wide (canvas px). Windows whose halos
/// touch are linked into one cluster; the outline is drawn around the whole cluster.
pub const HALO_PAD: i32 = 14;
/// A window's border can be grabbed this many screen px wide, even when zoomed out.
pub const GRAB_MIN_PX: f64 = 6.0;
pub const BACKGROUND: [f32; 4] = [0.07, 0.07, 0.08, 1.0];

// ---- behaviour ----------------------------------------------------------
/// cwm-style sloppy focus: focus follows the mouse (no raise on hover).
pub const SLOPPY_FOCUS: bool = true;
/// Number of cwm-style groups (workspaces). Keybinds below cover 1..=9.
pub const GROUPS: usize = 9;

// ---- infinity canvas ----------------------------------------------------
/// Hold this: wheel = zoom (windows shrink/grow), left-drag = pan the canvas.
pub const CANVAS_MOD: u8 = LOGO;
/// Zoom limits (1.0 = 100 %). Zooming in past 1.0 only blurs client buffers.
pub const ZOOM_MIN: f64 = 0.08;
pub const ZOOM_MAX: f64 = 1.0;
/// Zoom factor per wheel notch.
pub const ZOOM_STEP: f64 = 1.15;
/// Camera easing time constant in seconds. 0 = instant.
pub const CAMERA_SMOOTH: f64 = 0.10;
/// Keyboard pan: fraction of the screen per key press.
pub const PAN_STEP: f64 = 0.25;
/// Free space around a window for "focus view" / around all windows for "overview".
pub const FOCUS_MARGIN: f64 = 0.12;
pub const OVERVIEW_MARGIN: f64 = 0.06;
/// Windows bounce off the edges of the *home* screen (the canvas at 100 % from the
/// origin) instead of flying off into the canvas.
pub const SCREEN_WALLS: bool = false;

// ---- soup physics -------------------------------------------------------
/// Edges snap to neighbours / screen edges within this many px. 0 = no magnet.
pub const MAGNET_DIST: i32 = 14;
/// Gap left between snapped windows (borders already included), px.
pub const MAGNET_GAP: i32 = 0;
// ---- routes (windows flying along a closed figure) ----------------------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum RouteShape {
    /// Figure eight (infinity sign).
    Lemniscate,
    /// A circle that starts at the window's position.
    Circle,
}
pub const ROUTE_SHAPE: RouteShape = RouteShape::Lemniscate;
/// Seconds for one full lap.
pub const ROUTE_PERIOD: f64 = 30.0;
/// Size of the whole figure in window sizes: (width, height). 3.0 = 300 % of the window.
pub const ROUTE_SIZE: (f64, f64) = (3.0, 1.8);

// ---- gather (Alt+C): everything flies to the focused window ----------------
/// Seconds to fly in (and to fly back).
pub const GATHER_FLY_TIME: f64 = 0.9;
/// Seconds each window takes to slide into its free spot, and the delay between windows.
pub const GATHER_SETTLE_TIME: f64 = 0.45;
pub const GATHER_STAGGER: f64 = 0.05;
/// Extra space between windows when settled (canvas px, on top of the borders).
pub const GATHER_GAP: f64 = 10.0;

// ---- rotation ---------------------------------------------------------------
/// Degrees per wheel notch / key press while turning a window (Alt+Ctrl+wheel, Alt+[ and Alt+]).
pub const ROTATE_STEP_DEG: f64 = 5.0;
/// Within this many degrees of 0/90/180/270 the angle snaps.
pub const ROTATE_SNAP_DEG: f64 = 4.0;

/// Orbit (Alt+O, then click a window): one lap in seconds, and the gap factor
/// (1.0 = the two windows would just touch at their widest).
pub const ORBIT_PERIOD: f64 = 20.0;
pub const ORBIT_GAP: f64 = 1.15;
pub const ORBIT_CLOCKWISE: bool = true;
/// Border of the window waiting for you to click its orbit/follow target.
pub const BORDER_PICK: [f32; 4] = [0.85, 0.35, 0.85, 1.0];

/// Flying windows stretch along their motion: seconds of travel added to their length.
pub const ROUTE_STRETCH: f64 = 0.30;
/// ...but never by more than this fraction of their size.
pub const ROUTE_STRETCH_MAX: f64 = 0.35;
/// A fading trail of dots behind a flying window.
pub const ROUTE_TRAIL: bool = true;
/// Number of dots, and the distance between them (canvas px).
pub const ROUTE_TRAIL_LEN: usize = 36;
pub const ROUTE_TRAIL_STEP: f64 = 18.0;
/// Biggest dot (newest) on screen, px; they shrink and fade towards the tail.
pub const ROUTE_TRAIL_PX: f64 = 9.0;
pub const ROUTE_TRAIL_COLOR: [f32; 4] = [0.45, 0.62, 0.95, 1.0];

// ---- gummy windows ------------------------------------------------------
/// How fast an edge chases its real position (bigger = stiffer, shorter wobble).
pub const GUMMY_STIFFNESS: f64 = 380.0;
/// Velocity damping: lower = more wobble.
pub const GUMMY_DAMPING: f64 = 11.0;
/// Spring tying facing edges of neighbouring windows together.
pub const GUMMY_LINK: f64 = 520.0;
/// Each step along the chain from the dragged window is this much softer.
pub const GUMMY_FALLOFF: f64 = 1.4;
/// The dragged window's far edges lag behind the grabbed side by up to this factor.
pub const GUMMY_GRAB_LAG: f64 = 3.0;

/// Thrown windows keep sliding. 1.0 = release speed, 0.0 = no inertia.
pub const THROW_SCALE: f64 = 1.0;
/// Top speed of a thrown window, px/s.
pub const MAX_SPEED: f64 = 3000.0;
/// Slow-down of moving windows, 1/s (higher = stops sooner).
pub const FRICTION: f64 = 2.2;
/// Energy kept when bouncing off a screen edge (0..1).
pub const BOUNCE: f64 = 0.55;
/// Soup mode (drift + soft repulsion) on at startup? Toggle with MODKEY+s.
pub const SOUP_AT_START: bool = false;
/// Soup mode: slow wandering speed of free windows, px/s.
pub const DRIFT_SPEED: f64 = 7.0;
/// Soup mode: how fast overlapping windows push apart, 1/s.
pub const REPEL_RATE: f64 = 5.0;
/// MODKEY+Shift+s: random kick given to every unfocused window, px/s.
pub const SHAKE_SPEED: f64 = 450.0;

// ---- keyboard (TTY mode; empty = system/XKB env default) -----------------
// English + Russian; switch with Win+Space or Alt+Shift (pressed alone).
// Other toggles: "grp:caps_toggle", "grp:ctrl_shift_toggle", "grp:alt_space_toggle".
pub const XKB_LAYOUT: &str = "us,ru";
pub const XKB_VARIANT: &str = "";
pub const XKB_OPTIONS: &str = "grp:win_space_toggle,grp:alt_shift_toggle";

// ---- programs -----------------------------------------------------------
pub const TERMINAL: &[&str] = &["foot"];
pub const LAUNCHER: &[&str] = &["wofi", "--show", "drun"];

/// Started once when ferro-wc starts.
pub const WALLPAPER: &[&str] = &["sh", "-c", "swaybg -i ~/wall/wall.png -m fill"];
pub const BAR: &[&str] = &["waybar"];
pub const AUTOSTART: &[&[&str]] = &[WALLPAPER, BAR, TERMINAL];

// ---- keybinds -----------------------------------------------------------
#[derive(Clone, Copy)]
pub enum Action {
    Spawn(&'static [&'static str]),
    Close,
    FocusNext,
    FocusPrev,
    Maximize,
    /// Show group N (0-based).
    Group(usize),
    /// Send focused window to group N (0-based).
    SendToGroup(usize),
    Quit,
    /// Soup mode on/off (drift + soft repulsion).
    ToggleSoup,
    /// Kick all unfocused windows in random directions (breaks glued clusters).
    Shake,
    /// Camera: zoom in / out around the screen centre.
    ZoomIn,
    ZoomOut,
    /// Gummy (springy) look for the focused window.
    ToggleGummy,
    /// Same, for the focused window and its whole cluster.
    ToggleGummyCluster,
    /// Start/stop the focused window flying along its route.
    ToggleRoute,
    /// Same, for the focused window and its whole cluster.
    ToggleRouteCluster,
    /// Pick a window (next click) for the focused window to orbit.
    Orbit,
    /// Pick a window (next click) that the focused window's figure-eight follows.
    Follow,
    /// Leave the picking mode.
    CancelPick,
    /// Turn the focused window a step left / right, or back to upright.
    RotateLeft,
    RotateRight,
    RotateReset,
    RotateCamLeft,
    RotateCamRight,
    RotateCamReset,
    /// Fly all windows of the group to the focused one, or send them back.
    Gather,
    /// Save the screen to ~/Pictures/ferro-<time>.png.
    Screenshot,
    /// Camera: back to 100 % at the origin.
    ResetView,
    /// Camera: fit every window of this group; press again to go back.
    Overview,
    /// Camera: centre the focused window and fit it.
    FocusView,
    /// Camera: toggle a lock onto the focused window (the camera follows it).
    CameraLock,
    /// Camera: pan by a fraction of the screen (-1, 0 or 1 per axis).
    Pan(i32, i32),
    /// Internal: Ctrl+Alt+F1..F12 (TTY mode only). Not meant for KEYS.
    ChangeVt(i32),
}
use Action::*;

/// (modifiers, keysym, action). Keysyms are written as the *unshifted* key.
pub struct Key(pub u8, pub u32, pub Action);

pub const KEYS: &[Key] = &[
    Key(MODKEY | SHIFT, KEY_Return, Spawn(TERMINAL)),
    Key(MODKEY, KEY_p, Spawn(LAUNCHER)),
    Key(MODKEY | SHIFT, KEY_c, Close),
    Key(MODKEY, KEY_j, FocusNext),
    Key(MODKEY, KEY_k, FocusPrev),
    Key(MODKEY, KEY_Tab, FocusNext),
    Key(MODKEY | SHIFT, KEY_Tab, FocusPrev),
    Key(MODKEY, KEY_f, Maximize),
    Key(MODKEY | SHIFT, KEY_q, Quit),
    Key(MODKEY, KEY_s, ToggleSoup),
    Key(MODKEY | SHIFT, KEY_s, Shake),
    // gummy look: Alt+G = this window, Logo+Alt+G = its whole cluster
    Key(MODKEY, KEY_g, ToggleGummy),
    // route: Alt+R = fly the focused window along a figure eight
    Key(MODKEY, KEY_r, ToggleRoute),
    Key(MODKEY | LOGO, KEY_r, ToggleRouteCluster),
    // Alt+O: orbit a window (click it), Alt+Shift+O: figure-eight that follows a window
    Key(0, KEY_Print, Screenshot),
    Key(MODKEY, KEY_bracketleft, RotateLeft),
    Key(MODKEY, KEY_bracketright, RotateRight),
    Key(MODKEY | CTRL, KEY_0, RotateReset),
    // turn the whole view (everything); with the camera locked, Alt+[ / ] turn it too
    Key(LOGO, KEY_bracketleft, RotateCamLeft),
    Key(LOGO, KEY_bracketright, RotateCamRight),
    Key(LOGO | CTRL, KEY_0, RotateCamReset),
    Key(MODKEY, KEY_c, Gather),
    Key(MODKEY, KEY_o, Orbit),
    Key(MODKEY | SHIFT, KEY_o, Follow),
    Key(MODKEY | LOGO, KEY_g, ToggleGummyCluster),
    Key(CANVAS_MOD, KEY_equal, ZoomIn),
    Key(CANVAS_MOD, KEY_minus, ZoomOut),
    Key(CANVAS_MOD, KEY_0, ResetView),
    Key(CANVAS_MOD, KEY_a, Overview),
    Key(CANVAS_MOD, KEY_f, FocusView),
    Key(CANVAS_MOD, KEY_l, CameraLock),
    Key(CANVAS_MOD, KEY_Left, Pan(-1, 0)),
    Key(CANVAS_MOD, KEY_Right, Pan(1, 0)),
    Key(CANVAS_MOD, KEY_Up, Pan(0, -1)),
    Key(CANVAS_MOD, KEY_Down, Pan(0, 1)),
    Key(MODKEY, KEY_1, Group(0)),
    Key(MODKEY, KEY_2, Group(1)),
    Key(MODKEY, KEY_3, Group(2)),
    Key(MODKEY, KEY_4, Group(3)),
    Key(MODKEY, KEY_5, Group(4)),
    Key(MODKEY, KEY_6, Group(5)),
    Key(MODKEY, KEY_7, Group(6)),
    Key(MODKEY, KEY_8, Group(7)),
    Key(MODKEY, KEY_9, Group(8)),
    Key(MODKEY | SHIFT, KEY_1, SendToGroup(0)),
    Key(MODKEY | SHIFT, KEY_2, SendToGroup(1)),
    Key(MODKEY | SHIFT, KEY_3, SendToGroup(2)),
    Key(MODKEY | SHIFT, KEY_4, SendToGroup(3)),
    Key(MODKEY | SHIFT, KEY_5, SendToGroup(4)),
    Key(MODKEY | SHIFT, KEY_6, SendToGroup(5)),
    Key(MODKEY | SHIFT, KEY_7, SendToGroup(6)),
    Key(MODKEY | SHIFT, KEY_8, SendToGroup(7)),
    Key(MODKEY | SHIFT, KEY_9, SendToGroup(8)),
];

// Mouse (fixed): MODKEY+left-drag = move window, MODKEY+right-drag = resize window,
// CANVAS_MOD+left-drag = pan canvas, CANVAS_MOD+wheel = zoom.
