//! Routes: a window flies along a closed figure (a lemniscate by default), forever.
//! The figure is measured in window sizes (`ROUTE_SIZE`) and starts where the window is.

use std::f64::consts::TAU;

use smithay::{desktop::Window, utils::Point};

use crate::{
    config::{
        ORBIT_CLOCKWISE, ORBIT_GAP, ORBIT_PERIOD, RouteShape, ROUTE_PERIOD, ROUTE_SHAPE, ROUTE_SIZE, ROUTE_TRAIL, ROUTE_TRAIL_LEN, ROUTE_TRAIL_STEP,
    },
    state::{wd, Ferro},
};

/// Seconds to reach full speed after starting, so the window eases into its flight.
const EASE_IN: f64 = 2.0;

#[derive(Clone, Copy, Debug)]
pub struct Route {
    /// Where the figure is centred (world px): the window's centre when it was started.
    pub centre: Point<f64, smithay::utils::Logical>,
    /// Phase along the figure, radians.
    pub theta: f64,
    pub age: f64,
    /// Flight shared by a whole cluster: same id, same phase.
    pub id: u64,
    /// Size the figure is measured in (the cluster's bounding box); `None` = this window.
    pub span: Option<(f64, f64)>,
    /// Window centre relative to the figure's anchor (non-zero for cluster members).
    pub rel: (f64, f64),
    /// Current velocity, px/s (drives the stretch).
    pub vel: (f64, f64),
    pub mode: Mode,
    /// Figure mode with an anchor: figure centre minus the anchor's centre at the start.
    pub anchor_off: (f64, f64),
    /// Orbit mode: starting angle and distance from the anchor's centre.
    pub phase0: f64,
    pub r0: f64,
    /// Centre of the window on the previous tick (for the velocity).
    pub prev: (f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Fly the configured figure (around a fixed point, or following an anchor window).
    Figure,
    /// Circle around an anchor window.
    Orbit,
}

/// What the next click on a window means while picking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickMode {
    Orbit,
    Follow,
}

/// Offset from the figure's anchor for phase `theta`, for a window of `w` x `h` px.
pub fn offset(shape: RouteShape, theta: f64, w: f64, h: f64) -> (f64, f64) {
    let (ax, ay) = (ROUTE_SIZE.0 * w * 0.5, ROUTE_SIZE.1 * h * 0.5);
    match shape {
        // figure eight through the anchor: x = sin t, y = sin 2t
        RouteShape::Lemniscate => (ax * theta.sin(), ay * (2.0 * theta).sin()),
        // circle whose lowest... first point is the anchor
        RouteShape::Circle => (ax * theta.sin(), ay * (1.0 - theta.cos())),
    }
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Ferro {
    /// Alt+R: start or stop the focused window's own flight.
    /// Win+Alt+R: the same for the focused window together with its whole cluster.
    pub fn toggle_route(&mut self, cluster: bool) {
        let Some(w) = self.focused_window() else { return };
        if wd(&w).restore.get().is_some() {
            return;
        }
        if let Some(cur) = wd(&w).route.get() {
            // stop: this window, or everything that flies with it
            let all: Vec<_> = self.space.elements().cloned().collect();
            for m in all {
                let same = wd(&m).route.get().is_some_and(|r| r.id == cur.id);
                if m == w || (cluster && same) {
                    wd(&m).route.set(None);
                    *wd(&m).route_anchor.borrow_mut() = None;
                    wd(&m).trail.borrow_mut().clear();
                }
            }
            eprintln!("ferro-wc: route off");
            return;
        }
        let mut set = vec![w.clone()];
        if cluster {
            set.extend(self.cluster_of(&w));
        }
        let rects: Vec<_> = set
            .iter()
            .filter_map(|m| self.space.element_geometry(m))
            .collect();
        if rects.is_empty() {
            return;
        }
        let x0 = rects.iter().map(|g| g.loc.x).min().unwrap() as f64;
        let y0 = rects.iter().map(|g| g.loc.y).min().unwrap() as f64;
        let x1 = rects.iter().map(|g| g.loc.x + g.size.w).max().unwrap() as f64;
        let y1 = rects.iter().map(|g| g.loc.y + g.size.h).max().unwrap() as f64;
        let centre = Point::from(((x0 + x1) * 0.5, (y0 + y1) * 0.5));
        let id = self.start_time.elapsed().as_nanos() as u64;
        for m in &set {
            let Some(g) = self.space.element_geometry(m) else { continue };
            let d = wd(m);
            d.vel.set(Point::default());
            d.trail.borrow_mut().clear();
            d.route.set(Some(Route {
                centre,
                theta: 0.0,
                age: 0.0,
                id,
                span: cluster.then_some((x1 - x0, y1 - y0)),
                rel: (
                    g.loc.x as f64 + g.size.w as f64 * 0.5 - centre.x,
                    g.loc.y as f64 + g.size.h as f64 * 0.5 - centre.y,
                ),
                vel: (0.0, 0.0),
                mode: Mode::Figure,
                anchor_off: (0.0, 0.0),
                phase0: 0.0,
                r0: 0.0,
                prev: (
                    g.loc.x as f64 + g.size.w as f64 * 0.5,
                    g.loc.y as f64 + g.size.h as f64 * 0.5,
                ),
            }));
        }
        eprintln!("ferro-wc: route on{}", if cluster { " (cluster)" } else { "" });
    }

    /// Alt+O / Alt+Shift+O: stop a flight, or start picking the window to orbit / follow.
    pub fn begin_pick(&mut self, mode: PickMode) {
        let Some(w) = self.focused_window() else { return };
        if wd(&w).route.get().is_some() {
            self.toggle_route(false);
            return;
        }
        if wd(&w).restore.get().is_some() {
            return;
        }
        eprintln!("ferro-wc: click the window to {}", if mode == PickMode::Orbit { "orbit" } else { "follow" });
        self.pick = Some((w, mode));
    }

    /// The pick was answered by a click on `target`.
    pub fn finish_pick(&mut self, target: Option<Window>) {
        let Some((w, mode)) = self.pick.take() else { return };
        let Some(t) = target else { return };
        if t == w || wd(&t).route_anchor.borrow().as_ref() == Some(&w) {
            return; // not around itself, and no two windows chasing each other
        }
        let (Some(g), Some(tg)) = (self.space.element_geometry(&w), self.space.element_geometry(&t)) else {
            return;
        };
        let c = (g.loc.x as f64 + g.size.w as f64 * 0.5, g.loc.y as f64 + g.size.h as f64 * 0.5);
        let tc = (tg.loc.x as f64 + tg.size.w as f64 * 0.5, tg.loc.y as f64 + tg.size.h as f64 * 0.5);
        let (dx, dy) = (c.0 - tc.0, c.1 - tc.1);
        let d = wd(&w);
        d.vel.set(Point::default());
        d.trail.borrow_mut().clear();
        *d.route_anchor.borrow_mut() = Some(t);
        d.route.set(Some(Route {
            centre: Point::from((c.0, c.1)),
            theta: 0.0,
            age: 0.0,
            id: self.start_time.elapsed().as_nanos() as u64,
            span: None,
            rel: (0.0, 0.0),
            vel: (0.0, 0.0),
            mode: if mode == PickMode::Orbit { Mode::Orbit } else { Mode::Figure },
            anchor_off: (dx, dy),
            phase0: dy.atan2(dx),
            r0: dx.hypot(dy),
            prev: c,
        }));
        eprintln!("ferro-wc: {}", if mode == PickMode::Orbit { "orbit on" } else { "following on" });
    }

    /// Move every flying window one step along its figure.
    pub fn route_tick(&mut self, dt: f64) {
        let wins: Vec<_> = self.space.elements().cloned().collect();
        for w in wins {
            let d = wd(&w);
            let Some(mut r) = d.route.get() else { continue };
            if d.restore.get().is_some() {
                d.route.set(None);
                *d.route_anchor.borrow_mut() = None;
                continue;
            }
            let Some(g) = self.space.element_geometry(&w) else { continue };
            let (gw, gh) = (g.size.w as f64, g.size.h as f64);

            // the anchor window's centre now (if it is gone, keep the last known one)
            let anchor = d.route_anchor.borrow().clone();
            let anchor_geo = anchor.as_ref().and_then(|a| self.space.element_geometry(a));
            let anchor_c = anchor_geo.map(|a| (a.loc.x as f64 + a.size.w as f64 * 0.5, a.loc.y as f64 + a.size.h as f64 * 0.5));

            let ramp = smooth(r.age / EASE_IN);
            r.age += dt;
            let (cx, cy);
            match r.mode {
                Mode::Figure => {
                    let (sw, sh) = r.span.unwrap_or((gw, gh));
                    r.theta = (r.theta + TAU / ROUTE_PERIOD * dt * ramp).rem_euclid(TAU);
                    let (ox, oy) = offset(ROUTE_SHAPE, r.theta, sw, sh);
                    if let Some(ac) = anchor_c {
                        // the whole figure rides along with the anchor window
                        r.centre = Point::from((ac.0 + r.anchor_off.0, ac.1 + r.anchor_off.1));
                    }
                    cx = r.centre.x + r.rel.0 + ox;
                    cy = r.centre.y + r.rel.1 + oy;
                }
                Mode::Orbit => {
                    let dir = if ORBIT_CLOCKWISE { 1.0 } else { -1.0 };
                    r.theta += dir * TAU / ORBIT_PERIOD * dt * ramp;
                    let ac = anchor_c.unwrap_or((r.centre.x, r.centre.y));
                    // far enough that the two windows never overlap, reached smoothly
                    let target = anchor_geo
                        .map(|a| {
                            0.5 * (f64::hypot(a.size.w as f64, a.size.h as f64) + f64::hypot(gw, gh)) * ORBIT_GAP
                        })
                        .unwrap_or(r.r0);
                    let radius = r.r0 + (target - r.r0) * smooth(r.age / (EASE_IN * 2.0));
                    let ang = r.phase0 + r.theta;
                    cx = ac.0 + radius * ang.cos();
                    cy = ac.1 + radius * ang.sin();
                    r.centre = Point::from(ac);
                }
            }
            r.vel = ((cx - r.prev.0) / dt, (cy - r.prev.1) / dt);
            r.prev = (cx, cy);
            let pos = Point::from((cx - gw * 0.5, cy - gh * 0.5));
            d.route.set(Some(r));
            d.pos.set(pos);
            d.vel.set(Point::default());
            let loc = Point::from((pos.x.round() as i32, pos.y.round() as i32));
            if self.space.element_location(&w) != Some(loc) {
                self.space.map_element(w.clone(), loc, false);
            }
            // trail: remember where the centre was, a few times per second
            if ROUTE_TRAIL {
                let mut t = d.trail.borrow_mut();
                let due = t.back().is_none_or(|&(x, y)| (x - cx).hypot(y - cy) >= ROUTE_TRAIL_STEP);
                if due {
                    t.push_back((cx, cy));
                    while t.len() > ROUTE_TRAIL_LEN {
                        t.pop_front();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, PI};

    #[test]
    fn starts_at_the_anchor() {
        for s in [RouteShape::Lemniscate, RouteShape::Circle] {
            let (x, y) = offset(s, 0.0, 400.0, 300.0);
            assert!(x.abs() < 1e-9 && y.abs() < 1e-9);
        }
    }

    #[test]
    fn figure_eight_has_the_configured_extent() {
        let (w, h) = (400.0, 300.0);
        let mut xs = (f64::MAX, f64::MIN);
        let mut ys = (f64::MAX, f64::MIN);
        for i in 0..3600 {
            let (x, y) = offset(RouteShape::Lemniscate, i as f64 / 3600.0 * TAU, w, h);
            xs = (xs.0.min(x), xs.1.max(x));
            ys = (ys.0.min(y), ys.1.max(y));
        }
        assert!(((xs.1 - xs.0) - ROUTE_SIZE.0 * w).abs() < 1.0);
        assert!(((ys.1 - ys.0) - ROUTE_SIZE.1 * h).abs() < 1.0);
    }

    #[test]
    fn route_is_closed_and_crosses_itself_in_the_middle() {
        let a = offset(RouteShape::Lemniscate, 0.0, 100.0, 100.0);
        let b = offset(RouteShape::Lemniscate, TAU, 100.0, 100.0);
        assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9);
        let c = offset(RouteShape::Lemniscate, PI, 100.0, 100.0);
        assert!(c.0.abs() < 1e-9 && c.1.abs() < 1e-9);
        let top = offset(RouteShape::Lemniscate, FRAC_PI_2, 100.0, 100.0);
        assert!(top.0 > 0.0);
    }
}
