use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{FilterResult, ModifiersState},
        pointer::{AxisFrame, ButtonEvent, Focus, GrabStartData as PointerGrabStartData, MotionEvent},
    },
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};

use smithay::input::keyboard::keysyms::{KEY_XF86Switch_VT_1, KEY_XF86Switch_VT_12};

use crate::{
    config::{self, Action},
    grabs::{resize_grab::ResizeEdge, MoveSurfaceGrab, ResizeSurfaceGrab},
    physics::GrabKind,
    state::Ferro,
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

fn mod_bits(m: &ModifiersState) -> u8 {
    (m.alt as u8) * config::ALT
        | (m.logo as u8) * config::LOGO
        | (m.ctrl as u8) * config::CTRL
        | (m.shift as u8) * config::SHIFT
}

impl Ferro {
    /// The pointer moved to `screen` (output space). Pans the canvas while dragging it,
    /// otherwise forwards the pointer's *world* position to the clients.
    fn pointer_moved(&mut self, screen: Point<f64, Logical>, time: u32) {
        let old = self.ptr_screen;
        self.ptr_screen = screen;
        self.last_time = time;
        if self.panning {
            self.pan_by_screen(screen - old);
            return;
        }
        // Alt + middle button turns a window about its centre
        if let Some((w, raw, last)) = self.rotating.clone() {
            if let Some(c) = self.window_centre(&w) {
                // measured on the screen, so a camera that turns along does not disturb it
                let v = self.view();
                let cs = v.to_screen(smithay::utils::Point::from(c));
                let ang = (screen.y - cs.y).atan2(screen.x - cs.x);
                let pi = std::f64::consts::PI;
                let d = (ang - last + pi).rem_euclid(std::f64::consts::TAU) - pi;
                let raw = raw + d;
                self.rotating = Some((w.clone(), raw, ang));
                self.turn_window(&w, crate::rotate::snap(raw.rem_euclid(std::f64::consts::TAU)));
            }
            return;
        }
        // bars and launchers live in screen space and take the pointer first
        if let Some((surface, origin, _)) = self.layer_under(screen) {
            self.over_layer = true;
            let pointer = self.seat.get_pointer().unwrap();
            pointer.motion(
                self,
                Some((surface, origin)),
                &MotionEvent {
                    location: screen,
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
            pointer.frame(self);
            return;
        }
        self.over_layer = false;
        let pos = self.view().to_world(screen);
        self.send_pointer_motion(pos, time);
    }

    /// Focus-follows-mouse + motion event for a world position.
    pub fn send_pointer_motion(&mut self, pos: Point<f64, Logical>, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.seat.get_pointer().unwrap();

        if config::SLOPPY_FOCUS && !pointer.is_grabbed() {
            if let Some(w) = self.window_under(pos).map(|(w, _)| w) {
                if self.focused_window().as_ref() != Some(&w) {
                    self.focus(Some(w), false);
                }
            }
        }

        let under = self.surface_under(pos);
        // a rotated window gets the pointer in its own layout (grabs keep world coordinates)
        let location = if pointer.is_grabbed() {
            pos
        } else {
            self.window_under(pos).map_or(pos, |(_, q)| q)
        };
        pointer.motion(
            self,
            under,
            &MotionEvent {
                location,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        match event {
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let pressed = event.state() == KeyState::Pressed;

                let action = self.seat.get_keyboard().unwrap().input::<Action, _>(
                    self,
                    event.key_code(),
                    event.state(),
                    serial,
                    time,
                    |st, mods, handle| {
                        let sym = handle
                            .raw_latin_sym_or_raw_current_sym()
                            .unwrap_or_else(|| handle.modified_sym())
                            .raw();
                        let ms = handle.modified_sym().raw();
                        if (KEY_XF86Switch_VT_1..=KEY_XF86Switch_VT_12).contains(&ms) {
                            return FilterResult::Intercept(Action::ChangeVt((ms - KEY_XF86Switch_VT_1 + 1) as i32));
                        }
                        if st.pick.is_some() && sym == smithay::input::keyboard::keysyms::KEY_Escape {
                            return FilterResult::Intercept(Action::CancelPick);
                        }
                        let m = mod_bits(mods);
                        for config::Key(km, ks, a) in config::KEYS {
                            if *km == m && *ks == sym {
                                return FilterResult::Intercept(*a);
                            }
                        }
                        FilterResult::Forward
                    },
                );

                if pressed {
                    if let Some(a) = action {
                        self.run_action(a);
                    }
                }
            }
            InputEvent::PointerMotion { event, .. } => {
                let Some(bbox) = self.outputs_bbox() else { return };
                let mut pos = self.ptr_screen + event.delta();
                pos.x = pos.x.clamp(bbox.loc.x as f64, (bbox.loc.x + bbox.size.w) as f64 - 1.0);
                pos.y = pos.y.clamp(bbox.loc.y as f64, (bbox.loc.y + bbox.size.h) as f64 - 1.0);
                self.pointer_moved(pos, event.time_msec());
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let Some(output) = self.space.outputs().next() else { return };
                let Some(output_geo) = self.space.output_geometry(output) else { return };
                let pos = event.position_transformed(output_geo.size) + output_geo.loc.to_f64();
                self.pointer_moved(pos, event.time_msec());
            }
            InputEvent::PointerButton { event, .. } => {
                let pointer = self.seat.get_pointer().unwrap();
                let keyboard = self.seat.get_keyboard().unwrap();
                let serial = SERIAL_COUNTER.next_serial();
                let button = event.button_code();
                let button_state = event.state();
                self.last_time = event.time_msec();

                // Alt + middle button: turn the window under the pointer
                if button == BTN_MIDDLE {
                    if button_state == ButtonState::Released && self.rotating.is_some() {
                        self.rotating = None;
                        return;
                    }
                    if button_state == ButtonState::Pressed
                        && mod_bits(&keyboard.modifier_state()) == config::MODKEY
                        && !self.over_layer
                    {
                        let pos = self.view().to_world(self.ptr_screen);
                        if let Some((w, _)) = self.window_under(pos) {
                            if let Some(c) = self.window_centre(&w) {
                                self.focus(Some(w.clone()), true);
                                let a0 = crate::state::wd(&w).angle.get();
                                let cs = self.view().to_screen(smithay::utils::Point::from(c));
                                let sp = self.ptr_screen;
                                self.rotating = Some((w, a0, (sp.y - cs.y).atan2(sp.x - cs.x)));
                                return;
                            }
                        }
                    }
                }

                // clicks on a bar or launcher go straight to it
                if self.over_layer {
                    if button_state == ButtonState::Pressed {
                        if let Some((surface, _, wants_kb)) = self.layer_under(self.ptr_screen) {
                            if wants_kb {
                                keyboard.set_focus(self, Some(surface), serial);
                            }
                        }
                    }
                    pointer.button(
                        self,
                        &ButtonEvent {
                            button,
                            state: button_state,
                            serial,
                            time: event.time_msec(),
                        },
                    );
                    pointer.frame(self);
                    return;
                }

                // answering "which window?" for Alt+O / Alt+Shift+O
                if button_state == ButtonState::Released && self.swallow_release {
                    self.swallow_release = false;
                    return;
                }
                if button_state == ButtonState::Pressed && self.pick.is_some() {
                    let pos = self.view().to_world(self.ptr_screen);
                    let ring = (config::GRAB_MIN_PX / self.view().zoom).max(config::BORDER_WIDTH as f64);
                    let target = if button == BTN_LEFT {
                        self.grab_target(pos, ring).map(|(w, _)| w)
                    } else {
                        None
                    };
                    self.finish_pick(target);
                    self.swallow_release = true;
                    return;
                }

                // CANVAS_MOD + left button drags the canvas; clients never see that click
                if button == BTN_LEFT {
                    let mods = mod_bits(&keyboard.modifier_state());
                    if button_state == ButtonState::Pressed && !pointer.is_grabbed() && mods == config::CANVAS_MOD {
                        self.panning = true;
                        return;
                    }
                    if button_state == ButtonState::Released && self.panning {
                        self.panning = false;
                        return;
                    }
                }

                if ButtonState::Pressed == button_state && !pointer.is_grabbed() {
                    let pos = self.view().to_world(self.ptr_screen);
                    let ring = (config::GRAB_MIN_PX / self.view().zoom).max(config::BORDER_WIDTH as f64);
                    let mods = mod_bits(&keyboard.modifier_state());
                    match self.grab_target(pos, ring) {
                        Some((window, kind)) => {
                            self.focus(Some(window.clone()), true);
                            // move: MODKEY+left anywhere (halo = whole cluster, else this window alone),
                            // or a plain left press on a window's border (pulls it out of its cluster)
                            let move_it = button == BTN_LEFT
                                && ((mods == config::MODKEY) || (mods == 0 && kind == GrabKind::Ring));
                            let resize_it =
                                button == BTN_RIGHT && mods == config::MODKEY && kind != GrabKind::Halo;
                            if let Some(loc) = self.space.element_location(&window) {
                                let start_data = PointerGrabStartData {
                                    focus: None,
                                    button,
                                    location: pos,
                                };
                                if move_it {
                                    let drag_win = window.clone();
                                    let grab = MoveSurfaceGrab {
                                        start_data,
                                        window,
                                        initial_window_location: loc,
                                    };
                                    pointer.set_grab(self, grab, serial, Focus::Clear);
                                    self.begin_drag(drag_win, true, kind == GrabKind::Halo);
                                } else if resize_it {
                                    if let Some(top) = window.toplevel() {
                                        top.with_pending_state(|s| {
                                            s.states.set(xdg_toplevel::State::Resizing);
                                        });
                                        top.send_pending_configure();
                                        let rect = Rectangle::new(loc, window.geometry().size);
                                        let grab = ResizeSurfaceGrab::start(
                                            start_data,
                                            window.clone(),
                                            ResizeEdge::BOTTOM_RIGHT,
                                            rect,
                                        );
                                        pointer.set_grab(self, grab, serial, Focus::Clear);
                                        self.begin_drag(window, false, false);
                                    }
                                }
                            }
                        }
                        None => self.focus(None, false),
                    }
                }

                pointer.button(
                    self,
                    &ButtonEvent {
                        button,
                        state: button_state,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerAxis { event, .. } => {
                let mods = mod_bits(&self.seat.get_keyboard().unwrap().modifier_state());
                // Logo + Ctrl + wheel turns the whole view
                if mods == config::LOGO | config::CTRL {
                    let notches = event
                        .amount_v120(Axis::Vertical)
                        .map(|v| v / 120.0)
                        .or_else(|| event.amount(Axis::Vertical).map(|v| v / 15.0))
                        .unwrap_or(0.0);
                    if notches != 0.0 {
                        self.rotate_camera(notches);
                    }
                    return;
                }
                // Alt + Ctrl + wheel turns the focused window
                if mods == config::ALT | config::CTRL {
                    let notches = event
                        .amount_v120(Axis::Vertical)
                        .map(|v| v / 120.0)
                        .or_else(|| event.amount(Axis::Vertical).map(|v| v / 15.0))
                        .unwrap_or(0.0);
                    if notches != 0.0 {
                        self.rotate_focused(notches);
                    }
                    return;
                }
                // CANVAS_MOD + wheel zooms around the cursor; clients never see that scroll
                if mods & config::CANVAS_MOD == config::CANVAS_MOD {
                    let notches = event
                        .amount_v120(Axis::Vertical)
                        .map(|v| v / 120.0)
                        .or_else(|| event.amount(Axis::Vertical).map(|v| v / 15.0))
                        .unwrap_or(0.0);
                    if notches != 0.0 {
                        // wheel up (negative) zooms in, wheel down zooms out
                        self.zoom_by(config::ZOOM_STEP.powf(-notches), self.ptr_screen);
                    }
                    return;
                }
                let source = event.source();

                let horizontal_amount = event
                    .amount(Axis::Horizontal)
                    .unwrap_or_else(|| event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.);
                let vertical_amount = event
                    .amount(Axis::Vertical)
                    .unwrap_or_else(|| event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.);
                let horizontal_amount_discrete = event.amount_v120(Axis::Horizontal);
                let vertical_amount_discrete = event.amount_v120(Axis::Vertical);

                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                if horizontal_amount != 0.0 {
                    frame = frame.value(Axis::Horizontal, horizontal_amount);
                    if let Some(discrete) = horizontal_amount_discrete {
                        frame = frame.v120(Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical_amount != 0.0 {
                    frame = frame.value(Axis::Vertical, vertical_amount);
                    if let Some(discrete) = vertical_amount_discrete {
                        frame = frame.v120(Axis::Vertical, discrete as i32);
                    }
                }

                if source == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) {
                        frame = frame.stop(Axis::Horizontal);
                    }
                    if event.amount(Axis::Vertical) == Some(0.0) {
                        frame = frame.stop(Axis::Vertical);
                    }
                }

                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }
}
