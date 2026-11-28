use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    process::Command,
    sync::Arc,
};

use smithay::utils::IsAlive;
use smithay::{
    backend::renderer::element::solid::SolidColorBuffer,
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    backend::session::Session,
    input::{keyboard::XkbConfig, Seat, SeatState},
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction},
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Display, DisplayHandle,
        },
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::XdgShellState,
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};

use crate::config::{self, Action, BORDER_WIDTH};
use crate::CalloopData;

/// Per-window data, stored in the window's user data map.
#[derive(Default)]
pub struct WinData {
    pub group: Cell<usize>,
    /// Last known location while the window is hidden (other group).
    pub loc: Cell<Point<i32, Logical>>,
    /// Geometry to restore after un-maximizing.
    pub restore: Cell<Option<Rectangle<i32, Logical>>>,
    /// top, bottom, left, right border rectangles (stable ids => cheap damage).
    pub borders: RefCell<[SolidColorBuffer; 4]>,
    /// Sub-pixel position and velocity (px/s) for the soup physics.
    pub pos: Cell<Point<f64, Logical>>,
    pub vel: Cell<Point<f64, Logical>>,
    pub seed: Cell<f64>,
    /// Springy look (visual only); the state of its edge springs.
    pub gummy: Cell<bool>,
    /// Set while the window flies along its route.
    pub route: Cell<Option<crate::route::Route>>,
    /// The window this one orbits / follows.
    pub route_anchor: RefCell<Option<Window>>,
    /// Moved by a script (gather), not by physics.
    pub scripted: Cell<bool>,
    /// Rotation about the window centre, radians (0 = upright).
    pub angle: Cell<f64>,
    /// Recent centre positions of a flying window (world px), oldest first.
    pub trail: RefCell<std::collections::VecDeque<(f64, f64)>>,
    pub jelly: RefCell<crate::gummy::Jelly>,
}

pub fn wd(w: &Window) -> &WinData {
    w.user_data().get::<WinData>().expect("window without WinData")
}

pub struct Ferro {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub space: Space<Window>,
    pub loop_signal: LoopSignal,
    pub loop_handle: LoopHandle<'static, CalloopData>,

    /// Every toplevel, visible or hidden, in creation order.
    pub windows: Vec<Window>,
    pub cur_group: usize,

    // infinity canvas (one camera per group)
    pub cams: Vec<crate::canvas::Camera>,
    /// Where the pointer is on the screen (its world position is derived from this).
    pub ptr_screen: Point<f64, Logical>,
    /// A canvas pan (CANVAS_MOD + left drag) is in progress.
    pub panning: bool,
    /// Timestamp of the last input event (reused for synthetic pointer motion).
    pub last_time: u32,

    // soup physics
    pub soup: bool,
    pub drag: Option<crate::physics::DragTrack>,
    pub last_tick: std::time::Instant,
    seed_counter: u32,

    /// TTY (DRM/libinput) backend state, `None` when running nested under winit.
    pub tty: Option<crate::tty::Tty>,
    /// Fill + outline of the software cursor (TTY).
    pub cursor_bufs: RefCell<[SolidColorBuffer; 2]>,
    /// Pool of solid buffers for the halo outline pieces.
    pub halo_bufs: RefCell<Vec<SolidColorBuffer>>,
    pub trail_bufs: RefCell<Vec<SolidColorBuffer>>,
    /// Waiting for a click on the window to orbit/follow: (the flyer, what to do).
    pub pick: Option<(Window, crate::route::PickMode)>,
    /// The click that answered a pick is swallowed, and so is its release.
    pub swallow_release: bool,
    /// A layer surface (launcher, lock) holds the keyboard exclusively.
    pub layer_kb: Option<WlSurface>,
    /// The pointer is over a layer surface (bar, launcher): input goes there, not to windows.
    pub over_layer: bool,
    /// Screenshot requested; taken by the backend on its next frame.
    pub screenshot_pending: bool,
    pub gather: Option<crate::gather::Gather>,
    /// Compiled shaders for rotated windows (made on the first frame that needs them).
    pub rot_shaders: RefCell<Option<crate::rotate::Shaders>>,
    pub frame_no: Cell<usize>,
    /// A window being turned with Alt+middle button: (window, angle at start, pointer angle at start).
    pub rotating: Option<(Window, f64, f64)>,

    // Smithay State
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: smithay::wayland::shell::wlr_layer::WlrLayerShellState,
    #[allow(dead_code)]
    pub xdg_decoration_state: smithay::wayland::shell::xdg::decoration::XdgDecorationState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Ferro>,
    pub data_device_state: DataDeviceState,
    pub popups: PopupManager,

    pub seat: Seat<Self>,
}

impl Ferro {
    pub fn new(event_loop: &mut EventLoop<'static, CalloopData>, display: Display<Self>, seat_name: &str) -> Self {
        let start_time = std::time::Instant::now();
        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let layer_shell_state = smithay::wayland::shell::wlr_layer::WlrLayerShellState::new::<Self>(&dh);
        let xdg_decoration_state = smithay::wayland::shell::xdg::decoration::XdgDecorationState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let popups = PopupManager::default();

        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, seat_name);
        let xkb = XkbConfig {
            layout: config::XKB_LAYOUT,
            variant: config::XKB_VARIANT,
            options: (!config::XKB_OPTIONS.is_empty()).then(|| config::XKB_OPTIONS.to_string()),
            ..Default::default()
        };
        if seat.add_keyboard(xkb, 200, 25).is_err() {
            eprintln!("ferro-wc: invalid XKB config, falling back to defaults");
            seat.add_keyboard(Default::default(), 200, 25).unwrap();
        }
        seat.add_pointer();

        let space = Space::default();
        let socket_name = Self::init_wayland_listener(display, event_loop);
        let loop_signal = event_loop.get_signal();
        let loop_handle = event_loop.handle();

        Self {
            start_time,
            display_handle: dh,
            space,
            loop_signal,
            loop_handle,
            socket_name,
            windows: Vec::new(),
            cur_group: 0,
            cams: (0..config::GROUPS).map(|_| Default::default()).collect(),
            ptr_screen: Point::from((0.0, 0.0)),
            panning: false,
            last_time: 0,
            soup: config::SOUP_AT_START,
            drag: None,
            last_tick: std::time::Instant::now(),
            seed_counter: 0,
            tty: None,
            cursor_bufs: Default::default(),
            halo_bufs: Default::default(),
            trail_bufs: Default::default(),
            pick: None,
            swallow_release: false,
            layer_kb: None,
            over_layer: false,
            screenshot_pending: false,
            gather: None,
            rot_shaders: RefCell::new(None),
            frame_no: Cell::new(0),
            rotating: None,
            compositor_state,
            xdg_shell_state,
            layer_shell_state,
            xdg_decoration_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            popups,
            seat,
        }
    }

    fn init_wayland_listener(display: Display<Ferro>, event_loop: &mut EventLoop<CalloopData>) -> OsString {
        let listening_socket = ListeningSocketSource::new_auto().unwrap();
        let socket_name = listening_socket.socket_name().to_os_string();
        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                    .unwrap();
            })
            .expect("Failed to init the wayland event source.");

        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // Safety: we don't drop the display
                    unsafe {
                        display.get_mut().dispatch_clients(&mut state.state).unwrap();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .unwrap();

        socket_name
    }

    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        // rotated windows are asked in their own, unrotated layout
        let (window, q) = self.window_under(pos)?;
        let location = self.space.element_location(&window)? - window.geometry().loc;
        window
            .surface_under(q - location.to_f64(), WindowSurfaceType::ALL)
            .map(|(s, p)| (s, (p + location).to_f64()))
    }

    /// Layer surface (bar, launcher, notification) under a *screen* position.
    /// Returns the surface, its origin in screen coordinates and whether it wants the keyboard.
    pub fn layer_under(&self, screen: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>, bool)> {
        use smithay::desktop::layer_map_for_output;
        use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer};
        let output = self.space.outputs().next()?;
        let out_loc = self.space.output_geometry(output)?.loc.to_f64();
        let local = screen - out_loc;
        let map = layer_map_for_output(output);
        for layer in [Layer::Overlay, Layer::Top] {
            let Some(l) = map.layer_under(layer, local) else { continue };
            let Some(geo) = map.layer_geometry(l) else { continue };
            if let Some((s, p)) = l.surface_under(local - geo.loc.to_f64(), WindowSurfaceType::ALL) {
                let wants_kb = l.cached_state().keyboard_interactivity != KeyboardInteractivity::None;
                return Some((s, (p + geo.loc).to_f64() + out_loc, wants_kb));
            }
        }
        None
    }

    // ---- windows ---------------------------------------------------------

    /// Register and map a new toplevel in the current group, under the pointer (cwm style).
    pub fn add_window(&mut self, window: Window) {
        let group = self.cur_group;
        let seed = self.seed_counter as f64 * 2.399_963;
        self.seed_counter += 1;
        window.user_data().insert_if_missing(|| WinData {
            group: Cell::new(group),
            seed: Cell::new(seed),
            ..Default::default()
        });

        let mut pos: Point<i32, Logical> = self
            .seat
            .get_pointer()
            .map(|_| self.view().to_world(self.ptr_screen).to_i32_round())
            .unwrap_or_default();
        let vp = self.viewport_world();
        let (x0, y0) = (vp.loc.x.round() as i32, vp.loc.y.round() as i32);
        let (x1, y1) = (
            (vp.loc.x + vp.size.w).round() as i32,
            (vp.loc.y + vp.size.h).round() as i32,
        );
        pos.x = pos.x.clamp(x0, (x1 - 400).max(x0));
        pos.y = pos.y.clamp(y0, (y1 - 300).max(y0));

        self.windows.push(window.clone());
        self.space.map_element(window.clone(), pos, true);
        self.focus(Some(window), true);
    }

    pub fn remove_window(&mut self, surface: &WlSurface) {
        let Some(w) = self
            .windows
            .iter()
            .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
            .cloned()
        else {
            return;
        };
        self.windows.retain(|x| x != &w);
        self.space.unmap_elem(&w);
        if self.focused_window().is_none_or(|f| f == w) {
            self.focus_topmost();
        }
    }

    /// Bounding box of all outputs (pointer is clamped to this).
    pub fn outputs_bbox(&self) -> Option<Rectangle<i32, Logical>> {
        self.space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .reduce(|a, b| a.merge(b))
    }

    pub fn focused_window(&self) -> Option<Window> {
        let focus = self.seat.get_keyboard()?.current_focus()?;
        self.windows
            .iter()
            .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == &focus))
            .cloned()
    }

    pub fn focus(&mut self, win: Option<Window>, raise: bool) {
        // an exclusive layer surface (launcher) keeps the keyboard until it goes away
        if self.layer_kb.as_ref().is_some_and(|s| s.alive()) {
            return;
        }
        self.layer_kb = None;
        let serial = SERIAL_COUNTER.next_serial();
        let kb = self.seat.get_keyboard().unwrap();
        let surface = win
            .as_ref()
            .and_then(|w| w.toplevel())
            .map(|t| t.wl_surface().clone());
        if raise {
            if let Some(w) = &win {
                self.space.raise_element(w, false);
            }
        }
        for w in &self.windows {
            let _ = w.set_activated(Some(w) == win.as_ref());
            if let Some(t) = w.toplevel() {
                if t.is_initial_configure_sent() {
                    t.send_pending_configure();
                }
            }
        }
        kb.set_focus(self, surface, serial);
    }

    /// Focus the topmost visible window, or nothing.
    pub fn focus_topmost(&mut self) {
        let top = self.space.elements().next_back().cloned();
        self.focus(top, false);
    }

    pub fn cycle_focus(&mut self, dir: i32) {
        let vis: Vec<Window> = self
            .windows
            .iter()
            .filter(|w| wd(w).group.get() == self.cur_group)
            .cloned()
            .collect();
        if vis.is_empty() {
            return;
        }
        let idx = self
            .focused_window()
            .and_then(|c| vis.iter().position(|w| *w == c));
        let next = match idx {
            Some(i) => (i as i32 + dir).rem_euclid(vis.len() as i32) as usize,
            None => 0,
        };
        self.focus(Some(vis[next].clone()), true);
    }

    pub fn show_group(&mut self, g: usize) {
        if g >= config::GROUPS || g == self.cur_group {
            return;
        }
        self.cur_group = g;
        for w in self.windows.clone() {
            let d = wd(&w);
            if d.group.get() == g {
                self.space.map_element(w.clone(), d.loc.get(), false);
            } else if let Some(loc) = self.space.element_location(&w) {
                d.loc.set(loc);
                self.space.unmap_elem(&w);
            }
        }
        self.focus_topmost();
        self.refresh_pointer();
    }

    pub fn send_to_group(&mut self, g: usize) {
        if g >= config::GROUPS {
            return;
        }
        let Some(w) = self.focused_window() else { return };
        wd(&w).group.set(g);
        if g != self.cur_group {
            if let Some(loc) = self.space.element_location(&w) {
                wd(&w).loc.set(loc);
            }
            self.space.unmap_elem(&w);
            self.focus_topmost();
        }
    }

    pub fn close_focused(&mut self) {
        if let Some(t) = self.focused_window().as_ref().and_then(|w| w.toplevel()) {
            t.send_close();
        }
    }

    pub fn toggle_maximize(&mut self) {
        let Some(w) = self.focused_window() else { return };
        let Some(top) = w.toplevel() else { return };
        let d = wd(&w);
        if let Some(r) = d.restore.take() {
            top.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Maximized);
                s.size = Some(r.size);
            });
            top.send_pending_configure();
            self.space.map_element(w.clone(), r.loc, false);
        } else {
            // 100 % zoom around the screen centre; the window fills what is then on screen
            let Some(geo) = self.maximize_view() else { return };
            let cur = self.space.element_location(&w).unwrap_or_default();
            d.restore.set(Some(Rectangle::new(cur, w.geometry().size)));
            let b = BORDER_WIDTH;
            let size = (geo.size.w - 2 * b, geo.size.h - 2 * b).into();
            top.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Maximized);
                s.size = Some(size);
            });
            top.send_pending_configure();
            self.space
                .map_element(w.clone(), geo.loc + Point::from((b, b)), false);
        }
    }

    pub fn spawn(&self, cmd: &[&str]) {
        let Some((prog, args)) = cmd.split_first() else { return };
        match Command::new(prog).args(args).spawn() {
            Ok(mut child) => {
                // reap it so we don't leave zombies behind
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => eprintln!("ferro-wc: failed to spawn {prog}: {e}"),
        }
    }

    pub fn run_action(&mut self, a: Action) {
        match a {
            Action::Spawn(cmd) => self.spawn(cmd),
            Action::Close => self.close_focused(),
            Action::FocusNext => self.cycle_focus(1),
            Action::FocusPrev => self.cycle_focus(-1),
            Action::Maximize => self.toggle_maximize(),
            Action::Group(n) => self.show_group(n),
            Action::SendToGroup(n) => self.send_to_group(n),
            Action::Quit => self.loop_signal.stop(),
            Action::ToggleSoup => self.toggle_soup(),
            Action::Shake => self.shake(),
            Action::ToggleRoute => self.toggle_route(false),
            Action::ToggleRouteCluster => self.toggle_route(true),
            Action::Orbit => self.begin_pick(crate::route::PickMode::Orbit),
            Action::Follow => self.begin_pick(crate::route::PickMode::Follow),
            Action::CancelPick => self.pick = None,
            Action::Gather => self.toggle_gather(),
            Action::RotateLeft => self.rotate_focused(-1.0),
            Action::RotateRight => self.rotate_focused(1.0),
            Action::RotateReset => self.reset_rotation(),
            Action::RotateCamLeft => self.rotate_camera(-1.0),
            Action::RotateCamRight => self.rotate_camera(1.0),
            Action::RotateCamReset => self.reset_camera_angle(),
            Action::Screenshot => self.screenshot_pending = true,
            Action::ToggleGummy => self.toggle_gummy(false),
            Action::ToggleGummyCluster => self.toggle_gummy(true),
            Action::ZoomIn => self.zoom_center(config::ZOOM_STEP),
            Action::ZoomOut => self.zoom_center(1.0 / config::ZOOM_STEP),
            Action::ResetView => self.reset_view(),
            Action::Overview => self.overview(),
            Action::FocusView => self.focus_view(),
            Action::CameraLock => self.toggle_camera_lock(),
            Action::Pan(dx, dy) => self.pan_keys(dx, dy),
            Action::ChangeVt(n) => {
                if let Some(tty) = self.tty.as_mut() {
                    if let Err(e) = tty.session.change_vt(n) {
                        eprintln!("ferro-wc: failed to switch to VT {n}: {e}");
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
