//! Infinity canvas: a camera (pan + zoom) looking at the plane the windows live on.
//!
//! * world  = the coordinates windows are mapped at in `Space` (unbounded),
//! * screen = output space (what the monitors show).
//!
//!     screen = (world - origin) * zoom        world = origin + screen / zoom
//!
//! The pointer lives in *world* space (so grabs, hit-testing and focus keep working
//! unchanged); `Ferro::ptr_screen` remembers where it is on the screen.
//! Every group has its own camera.

use smithay::{
    desktop::Window,
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{config, state::Ferro};

type P = Point<f64, Logical>;
type Rf = Rectangle<f64, Logical>;

fn p(x: f64, y: f64) -> P {
    Point::from((x, y))
}

fn center(r: Rf) -> P {
    p(r.loc.x + r.size.w / 2.0, r.loc.y + r.size.h / 2.0)
}

/// The smallest axis-aligned world rectangle that holds everything `v` shows on `s`.
pub fn view_world_rect(v: &View, s: Rf) -> Rf {
    let corners = [
        s.loc,
        p(s.loc.x + s.size.w, s.loc.y),
        p(s.loc.x + s.size.w, s.loc.y + s.size.h),
        p(s.loc.x, s.loc.y + s.size.h),
    ]
    .map(|c| v.to_world(c));
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for c in corners {
        x0 = x0.min(c.x);
        y0 = y0.min(c.y);
        x1 = x1.max(c.x);
        y1 = y1.max(c.y);
    }
    Rectangle::new(p(x0, y0), Size::from((x1 - x0, y1 - y0)))
}

fn lerp(a: P, b: P, k: f64) -> P {
    p(a.x + (b.x - a.x) * k, a.y + (b.y - a.y) * k)
}

/// A static view of the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    /// World point that sits at screen (0, 0) before the view is turned.
    pub origin: P,
    /// The camera is turned by this angle (radians, clockwise on screen) ...
    pub angle: f64,
    /// ... about this screen point (the middle of the screen).
    pub pivot: P,
}

impl Default for View {
    fn default() -> Self {
        View {
            zoom: 1.0,
            origin: p(0.0, 0.0),
            angle: 0.0,
            pivot: p(0.0, 0.0),
        }
    }
}

impl View {
    pub fn to_world(&self, s: P) -> P {
        let u = if self.angle == 0.0 {
            s
        } else {
            let (sn, cs) = self.angle.sin_cos();
            let (dx, dy) = (s.x - self.pivot.x, s.y - self.pivot.y);
            p(self.pivot.x + cs * dx + sn * dy, self.pivot.y - sn * dx + cs * dy)
        };
        p(self.origin.x + u.x / self.zoom, self.origin.y + u.y / self.zoom)
    }

    pub fn to_screen(&self, w: P) -> P {
        let u = p((w.x - self.origin.x) * self.zoom, (w.y - self.origin.y) * self.zoom);
        if self.angle == 0.0 {
            return u;
        }
        let (sn, cs) = self.angle.sin_cos();
        let (dx, dy) = (u.x - self.pivot.x, u.y - self.pivot.y);
        p(self.pivot.x + cs * dx - sn * dy, self.pivot.y + sn * dx + cs * dy)
    }

    /// A screen-space vector (a pan, say) as a world-space one.
    pub fn vec_to_world(&self, d: P) -> P {
        let (sn, cs) = self.angle.sin_cos();
        p((cs * d.x + sn * d.y) / self.zoom, (-sn * d.x + cs * d.y) / self.zoom)
    }

    /// This view's turn, with `zoom` and the origin that puts world point `w` at screen `s`.
    pub fn anchor_to(self, zoom: f64, w: P, s: P) -> View {
        View { zoom, ..self }.fix_origin(w, s)
    }

    fn fix_origin(mut self, w: P, s: P) -> View {
        // to_screen(w) = pivot + R(((w - origin) * z) - pivot); solve for origin
        let (sn, cs) = self.angle.sin_cos();
        let (dx, dy) = (s.x - self.pivot.x, s.y - self.pivot.y);
        let u = p(self.pivot.x + cs * dx + sn * dy, self.pivot.y - sn * dx + cs * dy);
        self.origin = p(w.x - u.x / self.zoom, w.y - u.y / self.zoom);
        self
    }

    /// The view in which world point `w` appears at screen point `s`.
    pub fn anchored(zoom: f64, w: P, s: P) -> View {
        View {
            zoom,
            origin: p(w.x - s.x / zoom, w.y - s.y / zoom),
            ..View::default()
        }
    }

    /// The view that shows `rect` centred on `screen`, leaving `margin` (a fraction of
    /// the rect's size) free on every side.
    pub fn fit(rect: Rf, screen: Rf, margin: f64, min_zoom: f64, max_zoom: f64) -> View {
        let w = (rect.size.w * (1.0 + 2.0 * margin)).max(1.0);
        let h = (rect.size.h * (1.0 + 2.0 * margin)).max(1.0);
        let zoom = (screen.size.w / w)
            .min(screen.size.h / h)
            .clamp(min_zoom, max_zoom);
        View::anchored(zoom, center(rect), center(screen))
    }
}

#[derive(Clone, Default)]
pub struct Camera {
    /// What is on screen right now.
    pub cur: View,
    /// Where the camera is heading.
    pub goal: View,
    /// While zooming: keep this (world point, screen point) pair fixed.
    pub anchor: Option<(P, P)>,
    /// Follow this window (its centre stays at the screen centre).
    pub lock: Option<Window>,
    /// View (and lock) to return to when Overview is pressed again.
    pub saved: Option<(View, Option<Window>)>,
}

impl Ferro {
    pub fn view(&self) -> View {
        self.cams[self.cur_group].cur
    }

    fn screen_rect(&self) -> Option<Rf> {
        self.outputs_bbox().map(|b| b.to_f64())
    }

    /// The part of the canvas that is on screen right now (world coordinates).
    pub fn viewport_world(&self) -> Rf {
        let v = self.view();
        match self.screen_rect() {
            Some(s) => view_world_rect(&v, s),
            None => Rectangle::new(p(0.0, 0.0), Size::from((1920.0, 1080.0))),
        }
    }

    /// Window rectangle including its border, in world coordinates.
    fn outer_world_rect(&self, w: &Window) -> Option<Rf> {
        let g = self.space.element_geometry(w)?.to_f64();
        let b = config::BORDER_WIDTH as f64;
        Some(Rectangle::new(
            p(g.loc.x - b, g.loc.y - b),
            Size::from((g.size.w + 2.0 * b, g.size.h + 2.0 * b)),
        ))
    }

    pub fn is_camera_locked_to(&self, w: &Window) -> bool {
        self.cams[self.cur_group].lock.as_ref() == Some(w)
    }

    // ---- commands -----------------------------------------------------------

    /// Zoom by `factor` (> 1 zooms in), keeping the world point under screen point `at` fixed.
    pub fn zoom_by(&mut self, factor: f64, at: P) {
        let g = self.cur_group;
        let cam = &mut self.cams[g];
        let goal_zoom = (cam.goal.zoom * factor).clamp(config::ZOOM_MIN, config::ZOOM_MAX);
        if (goal_zoom - cam.goal.zoom).abs() < 1e-9 {
            return;
        }
        let w = cam.cur.to_world(at);
        cam.anchor = Some((w, at));
        cam.goal = View { angle: cam.goal.angle, pivot: cam.cur.pivot, ..cam.goal }.anchor_to(goal_zoom, w, at);
        cam.saved = None;
    }

    pub fn zoom_center(&mut self, factor: f64) {
        if let Some(s) = self.screen_rect() {
            self.zoom_by(factor, center(s));
        }
    }

    /// Drag the canvas: the content follows the cursor by `d` screen pixels.
    pub fn pan_by_screen(&mut self, d: P) {
        let g = self.cur_group;
        let cam = &mut self.cams[g];
        cam.lock = None;
        cam.saved = None;
        cam.anchor = None;
        let dw = cam.cur.vec_to_world(d);
        cam.cur.origin = p(cam.cur.origin.x - dw.x, cam.cur.origin.y - dw.y);
        cam.goal = cam.cur; // grabbing the canvas stops any animation
    }

    /// Smooth pan by a fraction of the screen (dx, dy in -1..=1).
    pub fn pan_keys(&mut self, dx: i32, dy: i32) {
        let Some(screen) = self.screen_rect() else { return };
        let g = self.cur_group;
        let cam = &mut self.cams[g];
        cam.lock = None;
        cam.saved = None;
        cam.anchor = None;
        let dw = cam.goal.vec_to_world(p(
            dx as f64 * screen.size.w * config::PAN_STEP,
            dy as f64 * screen.size.h * config::PAN_STEP,
        ));
        cam.goal.origin = p(cam.goal.origin.x + dw.x, cam.goal.origin.y + dw.y);
    }

    /// 100 % zoom, back at the origin.
    pub fn reset_view(&mut self) {
        let g = self.cur_group;
        let cam = &mut self.cams[g];
        cam.goal = View::default();
        cam.anchor = None;
        cam.lock = None;
        cam.saved = None;
    }

    /// Centre the focused window and zoom so it fits comfortably.
    pub fn focus_view(&mut self) {
        let Some(w) = self.focused_window() else { return };
        let Some(rect) = self.outer_world_rect(&w) else { return };
        let Some(screen) = self.screen_rect() else { return };
        let g = self.cur_group;
        let cam = &mut self.cams[g];
        cam.goal = View::fit(
            rect,
            screen,
            config::FOCUS_MARGIN,
            config::ZOOM_MIN,
            config::ZOOM_MAX.min(1.0),
        );
        cam.anchor = None;
        cam.saved = None;
        if cam.lock.is_some() {
            cam.lock = Some(w);
        }
    }

    /// Zoom out to see every window of this group; press again to return.
    pub fn overview(&mut self) {
        let g = self.cur_group;
        if let Some((view, lock)) = self.cams[g].saved.take() {
            let cam = &mut self.cams[g];
            cam.goal = view;
            cam.lock = lock;
            cam.anchor = None;
            return;
        }
        let Some(screen) = self.screen_rect() else { return };
        let union = self
            .space
            .elements()
            .filter_map(|w| self.outer_world_rect(w))
            .reduce(|a, b| a.merge(b));
        let Some(rect) = union else {
            self.reset_view();
            return;
        };
        let cam = &mut self.cams[g];
        cam.saved = Some((cam.goal, cam.lock.take()));
        cam.goal = View::fit(
            rect,
            screen,
            config::OVERVIEW_MARGIN,
            config::ZOOM_MIN,
            config::ZOOM_MAX.min(1.0),
        );
        cam.anchor = None;
    }

    /// Lock the camera onto the focused window (or release it).
    pub fn toggle_camera_lock(&mut self) {
        let g = self.cur_group;
        if self.cams[g].lock.take().is_some() {
            self.cams[g].saved = None;
            self.cams[g].goal.angle = 0.0; // the camera swings back upright
            return;
        }
        if let Some(w) = self.focused_window() {
            if self.space.element_location(&w).is_some() {
                let cam = &mut self.cams[g];
                cam.lock = Some(w);
                cam.saved = None;
                cam.anchor = None;
            }
        }
    }

    /// Prepare for a maximized window: go to 100 % around the screen centre and
    /// return the world rectangle that will then fill the screen.
    pub fn maximize_view(&mut self) -> Option<Rectangle<i32, Logical>> {
        let screen = self.screen_rect()?;
        let sc = center(screen);
        let g = self.cur_group;
        let cam = &mut self.cams[g];
        let wc = cam.goal.to_world(sc);
        cam.goal = View::anchored(1.0, wc, sc);
        cam.goal.pivot = sc;
        cam.anchor = Some((wc, sc));
        cam.saved = None;
        let origin = cam.goal.origin;
        Some(Rectangle::new(
            Point::from((origin.x.round() as i32, origin.y.round() as i32)),
            Size::from((screen.size.w.round() as i32, screen.size.h.round() as i32)),
        ))
    }

    // ---- pointer ------------------------------------------------------------

    /// Re-derive the world pointer position from the (unchanged) screen position, after
    /// the camera moved underneath the cursor.
    pub fn refresh_pointer(&mut self) {
        if self.panning {
            return;
        }
        let pos = self.view().to_world(self.ptr_screen);
        self.send_pointer_motion(pos, self.last_time);
    }

    // ---- animation ----------------------------------------------------------

    /// Advance the camera. Cheap when nothing moves.
    pub fn camera_tick(&mut self, dt: f64) {
        let Some(screen) = self.screen_rect() else { return };
        let sc = center(screen);
        let g = self.cur_group;
        let mut cam = self.cams[g].clone();
        let before = cam.cur;

        if let Some(w) = &cam.lock {
            if self.space.element_location(w).is_none() {
                cam.lock = None; // closed or sent to another group
                cam.goal.angle = 0.0;
            }
        }

        // while the user drags a window or the canvas, the camera keeps still
        let busy = self.drag.is_some() || self.panning;
        let follow = if busy {
            None
        } else {
            cam.lock
                .as_ref()
                .and_then(|w| self.space.element_geometry(w))
                .map(|g| center(g.to_f64()))
        };

        let k = if config::CAMERA_SMOOTH <= 0.0 {
            1.0
        } else {
            1.0 - (-dt / config::CAMERA_SMOOTH).exp()
        };

        // the turn eases along the short way round
        cam.cur.pivot = sc;
        cam.goal.pivot = sc;
        {
            let tau = std::f64::consts::TAU;
            let d = (cam.goal.angle - cam.cur.angle + std::f64::consts::PI).rem_euclid(tau) - std::f64::consts::PI;
            if d.abs() < 1e-4 {
                cam.cur.angle = cam.goal.angle;
            } else {
                cam.cur.angle += d * k;
            }
        }

        // zoom eases in log space, so every step feels the same
        let (z, zg) = (cam.cur.zoom, cam.goal.zoom);
        let zoom_done = (zg / z).ln().abs() < 1e-3;
        let nz = if zoom_done { zg } else { z * (zg / z).powf(k) };
        cam.cur.zoom = nz;

        if let Some(c) = follow {
            let want = cam.cur.anchor_to(nz, c, sc).origin;
            cam.cur.origin = lerp(cam.cur.origin, want, k);
            if (cam.cur.origin.x - want.x).abs() < 0.05 && (cam.cur.origin.y - want.y).abs() < 0.05 {
                cam.cur.origin = want;
            }
            cam.goal.origin = cam.goal.anchor_to(zg, c, sc).origin;
        } else if let Some((w, s)) = cam.anchor {
            cam.cur.origin = cam.cur.anchor_to(nz, w, s).origin;
            cam.goal.origin = cam.goal.anchor_to(zg, w, s).origin;
        } else {
            cam.cur.origin = lerp(cam.cur.origin, cam.goal.origin, k);
            if (cam.cur.origin.x - cam.goal.origin.x).abs() < 0.05
                && (cam.cur.origin.y - cam.goal.origin.y).abs() < 0.05
            {
                cam.cur.origin = cam.goal.origin;
            }
        }
        if zoom_done {
            cam.anchor = None;
        }

        let moved = cam.cur != before;
        self.cams[g] = cam;
        if moved {
            self.refresh_pointer();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: P, b: P) -> bool {
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
    }

    #[test]
    fn roundtrip_world_screen() {
        let v = View {
            zoom: 0.37,
            origin: p(-1200.5, 340.25),
            angle: 0.6,
            pivot: p(640.0, 360.0),
        };
        let s = p(512.0, 300.0);
        assert!(close(v.to_screen(v.to_world(s)), s));
        let w = p(-90.0, 7000.0);
        assert!(close(v.to_world(v.to_screen(w)), w));
    }

    #[test]
    fn anchor_to_keeps_the_point_fixed_when_turned() {
        let v = View { angle: 0.9, pivot: p(500.0, 300.0), ..View::default() };
        let (w, s) = (p(123.0, -77.0), p(222.0, 444.0));
        for z in [0.3, 1.0, 1.7] {
            assert!(close(v.anchor_to(z, w, s).to_screen(w), s));
        }
    }

    #[test]
    fn identity_view_is_identity() {
        let v = View::default();
        assert!(close(v.to_world(p(123.0, 45.0)), p(123.0, 45.0)));
    }

    #[test]
    fn zoom_out_shrinks_distances() {
        let v = View::anchored(0.5, p(100.0, 100.0), p(400.0, 300.0));
        // 200 world px apart -> 100 screen px apart
        let a = v.to_screen(p(100.0, 100.0));
        let b = v.to_screen(p(300.0, 100.0));
        assert!((b.x - a.x - 100.0).abs() < 1e-9);
    }

    #[test]
    fn anchored_keeps_the_point_fixed_at_any_zoom() {
        let w = p(777.0, -42.0);
        let s = p(640.0, 360.0);
        for z in [0.08, 0.25, 0.5, 1.0] {
            assert!(close(View::anchored(z, w, s).to_screen(w), s));
        }
    }

    #[test]
    fn fit_centres_and_scales() {
        let screen = Rectangle::new(p(0.0, 0.0), Size::from((1000.0, 500.0)));
        // 2000x500 rect -> limited by width: zoom 0.5 with no margin
        let rect = Rectangle::new(p(3000.0, 100.0), Size::from((2000.0, 500.0)));
        let v = View::fit(rect, screen, 0.0, 0.05, 1.0);
        assert!((v.zoom - 0.5).abs() < 1e-9);
        assert!(close(v.to_screen(center(rect)), center(screen)));
    }

    #[test]
    fn fit_never_zooms_in_past_the_limit() {
        let screen = Rectangle::new(p(0.0, 0.0), Size::from((1000.0, 500.0)));
        let tiny = Rectangle::new(p(10.0, 10.0), Size::from((50.0, 50.0)));
        assert_eq!(View::fit(tiny, screen, 0.1, 0.05, 1.0).zoom, 1.0);
        let huge = Rectangle::new(p(0.0, 0.0), Size::from((1.0e6, 1.0e6)));
        assert_eq!(View::fit(huge, screen, 0.1, 0.05, 1.0).zoom, 0.05);
    }
}
