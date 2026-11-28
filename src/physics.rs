//! "Soup" physics for floating windows:
//!  * magnetic edges (windows and screen edges),
//!  * glued clusters that follow a dragged window,
//!  * inertia for thrown windows,
//!  * soup mode: slow drift + soft repulsion (the focused window is the anchor).
//!
//! Everything is driven by `physics_tick()`, called once per rendered frame.

use std::time::Instant;

use smithay::{
    desktop::Window,
    utils::{Logical, Point},
};

use crate::{
    config::{
        BORDER_WIDTH, BOUNCE, DRIFT_SPEED, FRICTION, MAGNET_DIST, MAGNET_GAP, MAX_SPEED,
        SCREEN_WALLS,
        HALO_PAD, REPEL_RATE, SHAKE_SPEED, THROW_SCALE,
    },
    state::{wd, Ferro},
};

/// Below this release speed (px/s) a dropped window just stays put.
const MIN_THROW: f64 = 60.0;
/// Overlap tolerance for the soup repulsion test, px.
const TOUCH_TOL: f64 = 2.0;

/// Window rect including its border, in global logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
struct R {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl R {
    fn w(&self) -> f64 {
        self.x1 - self.x0
    }
    fn h(&self) -> f64 {
        self.y1 - self.y0
    }
    fn shift(&mut self, dx: f64, dy: f64) {
        self.x0 += dx;
        self.x1 += dx;
        self.y0 += dy;
        self.y1 += dy;
    }
}

/// Linked = the halos (outer rect + HALO_PAD on every side) touch or overlap.
fn touching(a: &R, b: &R) -> bool {
    let pad = 2.0 * HALO_PAD as f64;
    a.x0 - pad <= b.x1 && b.x0 - pad <= a.x1 && a.y0 - pad <= b.y1 && b.y0 - pad <= a.y1
}

/// Offset that snaps `r` onto nearby edges. Only snaps in the direction of travel `v`
/// (or when standing still), so a window can always be pulled away again.
fn snap(r: &R, others: &[R], bb: &R, v: (f64, f64), m: f64) -> (f64, f64) {
    if m <= 0.0 {
        return (0.0, 0.0);
    }
    let g = MAGNET_GAP as f64;
    let mut bx: Option<f64> = None;
    let mut by: Option<f64> = None;
    let consider = |best: &mut Option<f64>, d: f64, vel: f64| {
        if d.abs() <= m && vel * d >= 0.0 && best.is_none_or(|c| d.abs() < c.abs()) {
            *best = Some(d);
        }
    };
    for o in others {
        if r.y0 < o.y1 && r.y1 > o.y0 {
            consider(&mut bx, o.x1 + g - r.x0, v.0); // my left -> their right
            consider(&mut bx, o.x0 - g - r.x1, v.0); // my right -> their left
        }
        if r.x0 < o.x1 && r.x1 > o.x0 {
            consider(&mut by, o.y1 + g - r.y0, v.1);
            consider(&mut by, o.y0 - g - r.y1, v.1);
        }
    }
    consider(&mut bx, bb.x0 - r.x0, v.0);
    consider(&mut bx, bb.x1 - r.x1, v.0);
    consider(&mut by, bb.y0 - r.y0, v.1);
    consider(&mut by, bb.y1 - r.y1, v.1);
    (bx.unwrap_or(0.0), by.unwrap_or(0.0))
}

/// Keep `r` inside `bb` (if it fits), returning the applied shift.
fn clamp_into(r: &mut R, bb: &R) -> (f64, f64) {
    let (mut sx, mut sy) = (0.0, 0.0);
    if r.w() <= bb.w() {
        if r.x0 < bb.x0 {
            sx = bb.x0 - r.x0;
        } else if r.x1 > bb.x1 {
            sx = bb.x1 - r.x1;
        }
    }
    if r.h() <= bb.h() {
        if r.y0 < bb.y0 {
            sy = bb.y0 - r.y0;
        } else if r.y1 > bb.y1 {
            sy = bb.y1 - r.y1;
        }
    }
    r.shift(sx, sy);
    (sx, sy)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrabKind {
    Body,
    Ring,
    Halo,
}

/// Tracks an interactive move/resize so we can measure speed, snap and carry the cluster.
pub struct DragTrack {
    window: Window,
    is_move: bool,
    last_raw: Point<i32, Logical>,
    last_set: Point<i32, Logical>,
    vel: (f64, f64),
    cluster: Vec<Window>,
}

struct Body {
    win: Window,
    r: R,
    pos: Point<f64, Logical>,
    vel: (f64, f64),
    is_static: bool,
    fixed: bool,
    anchored: bool,
    seed: f64,
    cluster: usize,
    moved: bool,
}

impl Body {
    fn nudge(&mut self, dx: f64, dy: f64) {
        self.r.shift(dx, dy);
        self.pos.x += dx;
        self.pos.y += dy;
        self.moved = true;
    }
}

fn find(p: &mut [usize], mut i: usize) -> usize {
    while p[i] != i {
        p[i] = p[p[i]];
        i = p[i];
    }
    i
}

impl Ferro {
    fn outer_rect(&self, w: &Window) -> Option<R> {
        let (x0, y0, x1, y1) = self.rotated_world_rect(w)?;
        let b = BORDER_WIDTH as f64;
        Some(R {
            x0: x0 - b,
            y0: y0 - b,
            x1: x1 + b,
            y1: y1 + b,
        })
    }

    /// Windows linked (halo to halo, transitively) to `win`, not including it.
    pub fn cluster_of(&self, win: &Window) -> Vec<Window> {
        let items: Vec<(Window, R)> = self
            .space
            .elements()
            .filter(|w| wd(w).restore.get().is_none() && wd(w).route.get().is_none() && !self.tilted(w))
            .filter_map(|w| self.outer_rect(w).map(|r| (w.clone(), r)))
            .collect();
        let Some(start) = items.iter().position(|(w, _)| w == win) else {
            return Vec::new();
        };
        let mut seen = vec![false; items.len()];
        seen[start] = true;
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            for j in 0..items.len() {
                if !seen[j] && touching(&items[i].1, &items[j].1) {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        items
            .iter()
            .enumerate()
            .filter(|(i, _)| seen[*i] && *i != start)
            .map(|(_, (w, _))| w.clone())
            .collect()
    }

    /// Every halo group (a lone window is a group of one), as outer rects (border included).
    pub fn halo_clusters(&self) -> Vec<Vec<(i32, i32, i32, i32)>> {
        let items: Vec<(R, bool)> = self
            .space
            .elements()
            .filter(|w| wd(w).restore.get().is_none() && !self.tilted(w))
            .filter_map(|w| self.outer_rect(w).map(|r| (r, wd(w).route.get().is_some() || wd(w).scripted.get())))
            .collect();
        let flying: Vec<bool> = items.iter().map(|i| i.1).collect();
        let items: Vec<R> = items.into_iter().map(|i| i.0).collect();
        let mut parent: Vec<usize> = (0..items.len()).collect();
        for i in 0..items.len() {
            for j in i + 1..items.len() {
                // a flying window keeps its own halo and never links
                if !flying[i] && !flying[j] && touching(&items[i], &items[j]) {
                    let (a, c) = (find(&mut parent, i), find(&mut parent, j));
                    if a != c {
                        parent[a] = c;
                    }
                }
            }
        }
        let mut groups: std::collections::BTreeMap<usize, Vec<(i32, i32, i32, i32)>> = Default::default();
        for i in 0..items.len() {
            let r = find(&mut parent, i);
            let it = items[i];
            groups
                .entry(r)
                .or_default()
                .push((it.x0 as i32, it.y0 as i32, it.x1 as i32, it.y1 as i32));
        }
        groups.into_values().collect()
    }

    /// What lies under a world position: the window body, its border ring, or the halo
    /// of a cluster. `ring` is the grab width around a window in world px.
    pub fn grab_target(&self, pos: Point<f64, Logical>, ring: f64) -> Option<(Window, GrabKind)> {
        if let Some((w, _)) = self.window_under(pos) {
            return Some((w, GrabKind::Body));
        }
        for w in self.space.elements().rev() {
            if let Some(g) = self.space.element_geometry(w) {
                let (x0, y0) = (g.loc.x as f64 - ring, g.loc.y as f64 - ring);
                let (x1, y1) = ((g.loc.x + g.size.w) as f64 + ring, (g.loc.y + g.size.h) as f64 + ring);
                if pos.x >= x0 && pos.x < x1 && pos.y >= y0 && pos.y < y1 {
                    return Some((w.clone(), GrabKind::Ring));
                }
            }
        }
        let pad = HALO_PAD as f64;
        for w in self.space.elements().rev() {
            if wd(w).restore.get().is_some() {
                continue;
            }
            if self.tilted(w) {
                // turned halo: test in the window's own layout
                let (Some(g), Some(c)) = (self.space.element_geometry(w), self.window_centre(w)) else { continue };
                let (qx, qy) = crate::rotate::unrotate((pos.x, pos.y), c, wd(w).angle.get());
                let e = BORDER_WIDTH as f64 + pad;
                if (qx - c.0).abs() < g.size.w as f64 * 0.5 + e && (qy - c.1).abs() < g.size.h as f64 * 0.5 + e {
                    return Some((w.clone(), GrabKind::Halo));
                }
                continue;
            }
            let Some(r) = self.outer_rect(w) else { continue };
            if pos.x >= r.x0 - pad && pos.x < r.x1 + pad && pos.y >= r.y0 - pad && pos.y < r.y1 + pad {
                return Some((w.clone(), GrabKind::Halo));
            }
        }
        None
    }

    /// The window being moved/resized by the pointer right now.
    pub fn drag_window(&self) -> Option<Window> {
        let d = self.drag.as_ref()?;
        let grabbed = self.seat.get_pointer().is_some_and(|p| p.is_grabbed());
        (grabbed && d.is_move).then(|| d.window.clone())
    }

    /// Call when a move/resize grab starts.
    /// `with_cluster`: carry every window linked to `window` (grabbed by the halo).
    pub fn begin_drag(&mut self, window: Window, is_move: bool, with_cluster: bool) {
        let loc = self.space.element_location(&window).unwrap_or_default();
        wd(&window).vel.set(Point::default());
        wd(&window).pos.set(loc.to_f64());
        wd(&window).route.set(None); // grabbing a flying window takes control
        self.gather_forget(&window);
        let cluster = if is_move && with_cluster { self.cluster_of(&window) } else { Vec::new() };
        self.drag = Some(DragTrack {
            window,
            is_move,
            last_raw: loc,
            last_set: loc,
            vel: (0.0, 0.0),
            cluster,
        });
    }

    pub fn toggle_soup(&mut self) {
        self.soup = !self.soup;
        eprintln!("ferro-wc: soup mode {}", if self.soup { "on" } else { "off" });
    }

    /// Random kick for every unfocused window.
    pub fn shake(&mut self) {
        let focused = self.focused_window();
        let t = self.start_time.elapsed().as_secs_f64();
        for w in self.space.elements() {
            let d = wd(w);
            if d.restore.get().is_some() || Some(w) == focused.as_ref() {
                continue;
            }
            let a = d.seed.get() * 7.0 + t * 13.0;
            if let Some(loc) = self.space.element_location(w) {
                d.pos.set(loc.to_f64());
            }
            d.vel.set(Point::from((SHAKE_SPEED * a.sin(), SHAKE_SPEED * a.cos())));
        }
    }

    /// `zoom`: speeds and the magnet reach are measured in *screen* pixels.
    fn update_drag(&mut self, dt: f64, bb: &R, zoom: f64) {
        let Some(mut d) = self.drag.take() else { return };
        let Some(cur) = self.space.element_location(&d.window) else { return };
        let grabbed = self.seat.get_pointer().is_some_and(|p| p.is_grabbed());

        if !grabbed {
            // released: single windows keep the speed they were thrown with
            if d.is_move && d.cluster.is_empty() && THROW_SCALE > 0.0 {
                let sp = d.vel.0.hypot(d.vel.1);
                if sp * zoom > MIN_THROW {
                    let f = THROW_SCALE * sp.min(MAX_SPEED / zoom) / sp;
                    let w = wd(&d.window);
                    w.pos.set(cur.to_f64());
                    w.vel.set(Point::from((d.vel.0 * f, d.vel.1 * f)));
                }
            }
            return;
        }
        if !d.is_move {
            d.last_raw = cur;
            d.last_set = cur;
            self.drag = Some(d);
            return;
        }

        // `cur` is either where the grab put the window, or where we left it last tick.
        let raw = if cur == d.last_set { d.last_raw } else { cur };
        let delta = raw - d.last_raw;
        let inst = (delta.x as f64 / dt, delta.y as f64 / dt);
        d.vel.0 += (inst.0 - d.vel.0) * 0.35;
        d.vel.1 += (inst.1 - d.vel.1) * 0.35;

        if delta.x != 0 || delta.y != 0 {
            for m in &d.cluster {
                if let Some(l) = self.space.element_location(m) {
                    self.space.map_element(m.clone(), l + delta, false);
                }
            }
        }

        let mut target = raw;
        if let Some(geo) = self.space.element_geometry(&d.window) {
            let b = BORDER_WIDTH as f64;
            let r = R {
                x0: raw.x as f64 - b,
                y0: raw.y as f64 - b,
                x1: (raw.x + geo.size.w) as f64 + b,
                y1: (raw.y + geo.size.h) as f64 + b,
            };
            let others: Vec<R> = self
                .space
                .elements()
                .filter(|w| **w != d.window && !d.cluster.contains(*w) && wd(w).restore.get().is_none())
                .filter_map(|w| self.outer_rect(w))
                .collect();
            let (sx, sy) = snap(&r, &others, bb, d.vel, MAGNET_DIST as f64 / zoom);
            target = Point::from((raw.x + sx.round() as i32, raw.y + sy.round() as i32));
        }
        if target != cur {
            self.space.map_element(d.window.clone(), target, false);
        }
        d.last_set = target;
        d.last_raw = raw;
        self.drag = Some(d);
    }

    /// Advance the simulation. Cheap when nothing moves.
    pub fn physics_tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64();
        if dt < 0.002 {
            return;
        }
        self.last_tick = now;
        let dt = dt.min(0.05);
        self.camera_tick(dt);
        let Some(ob) = self.outputs_bbox() else { return };
        // the canvas is infinite: walls only exist if SCREEN_WALLS asks for them
        let bb = if SCREEN_WALLS {
            R {
                x0: ob.loc.x as f64,
                y0: ob.loc.y as f64,
                x1: (ob.loc.x + ob.size.w) as f64,
                y1: (ob.loc.y + ob.size.h) as f64,
            }
        } else {
            R {
                x0: -1.0e9,
                y0: -1.0e9,
                x1: 1.0e9,
                y1: 1.0e9,
            }
        };
        let zoom = self.view().zoom;
        let reach = MAGNET_DIST as f64 / zoom;
        let t = self.start_time.elapsed().as_secs_f64();

        self.update_drag(dt, &bb, zoom);
        self.route_tick(dt);
        self.gather_tick(dt);

        let focused = self.focused_window();
        let drag_win = self.drag.as_ref().map(|d| d.window.clone());
        let carried: Vec<Window> = self.drag.as_ref().map(|d| d.cluster.clone()).unwrap_or_default();
        let b = BORDER_WIDTH as f64;

        // ---- gather bodies ---------------------------------------------------
        let mut bodies: Vec<Body> = Vec::new();
        for w in self.space.elements() {
            let Some(geo) = self.space.element_geometry(w) else { continue };
            let d = wd(w);
            let mut pos = d.pos.get();
            let mut vel = d.vel.get();
            if (pos.x.round() as i32, pos.y.round() as i32) != (geo.loc.x, geo.loc.y) {
                // moved by someone else (grab, maximize, new window): adopt, drop speed
                pos = geo.loc.to_f64();
                vel = Point::default();
            }
            let is_static = d.restore.get().is_some() || d.route.get().is_some() || d.scripted.get();
            let dragged = drag_win.as_ref() == Some(w);
            let is_carried = carried.contains(w);
            bodies.push(Body {
                win: w.clone(),
                r: R {
                    x0: pos.x - b,
                    y0: pos.y - b,
                    x1: pos.x + geo.size.w as f64 + b,
                    y1: pos.y + geo.size.h as f64 + b,
                },
                pos,
                vel: (vel.x, vel.y),
                is_static,
                fixed: is_static || dragged || is_carried,
                anchored: focused.as_ref() == Some(w),
                seed: d.seed.get(),
                cluster: 0,
                moved: false,
            });
        }
        let n = bodies.len();

        // ---- glued clusters (union-find over contacts) ----------------------
        let mut parent: Vec<usize> = (0..n).collect();
        for i in 0..n {
            if bodies[i].is_static {
                continue;
            }
            for j in i + 1..n {
                if !bodies[j].is_static && touching(&bodies[i].r, &bodies[j].r) {
                    let (a, c) = (find(&mut parent, i), find(&mut parent, j));
                    if a != c {
                        parent[a] = c;
                    }
                }
            }
        }
        let mut size = vec![0usize; n];
        for i in 0..n {
            let r = find(&mut parent, i);
            bodies[i].cluster = r;
            size[r] += 1;
        }

        // ---- motion: inertia, drift, walls, magnet --------------------------
        let k = 1.0 - (-FRICTION * dt).exp();
        for i in 0..n {
            if bodies[i].fixed {
                continue;
            }
            let free = self.soup && !bodies[i].anchored && size[bodies[i].cluster] == 1;
            let (tx, ty) = if free {
                let s = bodies[i].seed;
                (
                    DRIFT_SPEED * (t * 0.21 + s).sin(),
                    DRIFT_SPEED * (t * 0.17 + s * 1.3).cos(),
                )
            } else {
                (0.0, 0.0)
            };
            let mut v = bodies[i].vel;
            v.0 += (tx - v.0) * k;
            v.1 += (ty - v.1) * k;
            if !self.soup && v.0.hypot(v.1) < 3.0 {
                v = (0.0, 0.0);
            }
            if v == (0.0, 0.0) {
                bodies[i].vel = v;
                continue;
            }

            let mut r = bodies[i].r;
            let (mut dx, mut dy) = (v.0 * dt, v.1 * dt);
            r.shift(dx, dy);

            // hard walls (bounce)
            if r.w() <= bb.w() {
                if r.x0 < bb.x0 {
                    let s = bb.x0 - r.x0;
                    r.shift(s, 0.0);
                    dx += s;
                    v.0 = v.0.abs() * BOUNCE;
                } else if r.x1 > bb.x1 {
                    let s = bb.x1 - r.x1;
                    r.shift(s, 0.0);
                    dx += s;
                    v.0 = -v.0.abs() * BOUNCE;
                }
            }
            if r.h() <= bb.h() {
                if r.y0 < bb.y0 {
                    let s = bb.y0 - r.y0;
                    r.shift(0.0, s);
                    dy += s;
                    v.1 = v.1.abs() * BOUNCE;
                } else if r.y1 > bb.y1 {
                    let s = bb.y1 - r.y1;
                    r.shift(0.0, s);
                    dy += s;
                    v.1 = -v.1.abs() * BOUNCE;
                }
            }

            // magnet: stick to whatever we are flying into
            let others: Vec<R> = bodies
                .iter()
                .enumerate()
                .filter(|(j, o)| *j != i && !o.is_static)
                .map(|(_, o)| o.r)
                .collect();
            let (sx, sy) = snap(&r, &others, &bb, v, reach);
            if sx != 0.0 {
                r.shift(sx, 0.0);
                dx += sx;
                v.0 = 0.0;
            }
            if sy != 0.0 {
                r.shift(0.0, sy);
                dy += sy;
                v.1 = 0.0;
            }

            bodies[i].vel = v;
            bodies[i].nudge(dx, dy);
        }

        // ---- soup: soft repulsion between free windows -----------------------
        if self.soup {
            for i in 0..n {
                for j in i + 1..n {
                    if bodies[i].is_static || bodies[j].is_static || bodies[i].cluster == bodies[j].cluster {
                        continue;
                    }
                    let wi = if bodies[i].anchored || bodies[i].fixed { 0.0 } else { 1.0 };
                    let wj = if bodies[j].anchored || bodies[j].fixed { 0.0 } else { 1.0 };
                    if wi + wj == 0.0 {
                        continue;
                    }
                    let (a, c) = (bodies[i].r, bodies[j].r);
                    let px = a.x1.min(c.x1) - a.x0.max(c.x0);
                    let py = a.y1.min(c.y1) - a.y0.max(c.y0);
                    if px <= TOUCH_TOL || py <= TOUCH_TOL {
                        continue;
                    }
                    let step = (REPEL_RATE * dt).min(1.0);
                    let (mut ax, mut ay) = (0.0, 0.0);
                    if px < py {
                        let dir = if a.x0 + a.x1 < c.x0 + c.x1 { -1.0 } else { 1.0 };
                        ax = dir * px * step;
                    } else {
                        let dir = if a.y0 + a.y1 < c.y0 + c.y1 { -1.0 } else { 1.0 };
                        ay = dir * py * step;
                    }
                    let tot = wi + wj;
                    if wi > 0.0 {
                        bodies[i].nudge(ax * wi / tot, ay * wi / tot);
                    }
                    if wj > 0.0 {
                        bodies[j].nudge(-ax * wj / tot, -ay * wj / tot);
                    }
                }
            }
            for bd in bodies.iter_mut().filter(|b| b.moved && !b.fixed) {
                let (sx, sy) = clamp_into(&mut bd.r, &bb);
                bd.pos.x += sx;
                bd.pos.y += sy;
            }
        }

        // ---- write back ------------------------------------------------------
        for bd in &bodies {
            let d = wd(&bd.win);
            d.pos.set(bd.pos);
            d.vel.set(Point::from(bd.vel));
            if bd.moved {
                let loc = Point::from((bd.pos.x.round() as i32, bd.pos.y.round() as i32));
                if self.space.element_location(&bd.win) != Some(loc) {
                    self.space.map_element(bd.win.clone(), loc, false);
                }
            }
        }
        self.gummy_tick(dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: f64, y0: f64, x1: f64, y1: f64) -> R {
        R { x0, y0, x1, y1 }
    }
    const BB: R = R { x0: 0.0, y0: 0.0, x1: 1000.0, y1: 800.0 };

    #[test]
    fn halos_link_nearby_windows() {
        let a = r(100.0, 100.0, 300.0, 300.0);
        assert!(touching(&a, &r(300.0, 120.0, 500.0, 280.0))); // side by side
        assert!(touching(&a, &r(320.0, 120.0, 500.0, 280.0))); // 20px apart: halos touch
        assert!(touching(&a, &r(310.0, 310.0, 500.0, 500.0))); // diagonal, halos overlap
        assert!(!touching(&a, &r(340.0, 120.0, 500.0, 280.0))); // 40px apart
    }

    #[test]
    fn snaps_to_neighbour_when_close() {
        let o = [r(100.0, 100.0, 300.0, 300.0)];
        // my left edge 10px right of their right edge, standing still
        let me = r(310.0, 120.0, 400.0, 280.0);
        let (dx, dy) = snap(&me, &o, &BB, (0.0, 0.0), 14.0);
        assert_eq!((dx, dy), (-10.0, 0.0));
    }

    #[test]
    fn no_snap_when_too_far_or_moving_away() {
        let o = [r(100.0, 100.0, 300.0, 300.0)];
        let me = r(340.0, 120.0, 430.0, 280.0);
        assert_eq!(snap(&me, &o, &BB, (0.0, 0.0), 14.0), (0.0, 0.0)); // 40px > MAGNET_DIST
        let me = r(310.0, 120.0, 400.0, 280.0);
        assert_eq!(snap(&me, &o, &BB, (200.0, 0.0), 14.0).0, 0.0); // moving away: free to leave
        assert_eq!(snap(&me, &o, &BB, (-200.0, 0.0), 14.0).0, -10.0); // moving towards: sticks
    }

    #[test]
    fn snaps_to_screen_edge() {
        let me = r(8.0, 300.0, 208.0, 500.0);
        assert_eq!(snap(&me, &[], &BB, (0.0, 0.0), 14.0), (-8.0, 0.0));
        let me = r(700.0, 590.0, 900.0, 790.0);
        assert_eq!(snap(&me, &[], &BB, (0.0, 0.0), 14.0), (0.0, 10.0));
    }

    #[test]
    fn no_snap_to_window_beside_diagonally() {
        let o = [r(100.0, 100.0, 300.0, 300.0)];
        let me = r(310.0, 400.0, 400.0, 500.0); // no vertical overlap
        assert_eq!(snap(&me, &o, &BB, (0.0, 0.0), 14.0).0, 0.0);
    }

    #[test]
    fn clamp_keeps_window_inside() {
        let mut me = r(-20.0, 780.0, 180.0, 900.0);
        let (sx, sy) = clamp_into(&mut me, &BB);
        assert_eq!((sx, sy), (20.0, -100.0));
        assert_eq!(me, r(0.0, 680.0, 200.0, 800.0));
    }
}

#[cfg(test)]
mod zoom_tests {
    use super::*;

    #[test]
    fn magnet_reach_is_a_screen_distance() {
        let o = [R { x0: 100.0, y0: 100.0, x1: 300.0, y1: 300.0 }];
        let bb = R { x0: -1e9, y0: -1e9, x1: 1e9, y1: 1e9 };
        let me = R { x0: 340.0, y0: 120.0, x1: 430.0, y1: 280.0 }; // 40 world px away
        // at 100 % the reach is 14 px: no snap; zoomed out to 25 % it is 56 world px: snap
        assert_eq!(snap(&me, &o, &bb, (0.0, 0.0), 14.0).0, 0.0);
        assert_eq!(snap(&me, &o, &bb, (0.0, 0.0), 14.0 / 0.25).0, -40.0);
    }

    #[test]
    fn infinite_bounds_never_snap_or_clamp() {
        let bb = R { x0: -1e9, y0: -1e9, x1: 1e9, y1: 1e9 };
        let me = R { x0: -5000.0, y0: 4000.0, x1: -4800.0, y1: 4200.0 };
        assert_eq!(snap(&me, &[], &bb, (0.0, 0.0), 14.0), (0.0, 0.0));
        let mut m2 = me;
        assert_eq!(clamp_into(&mut m2, &bb), (0.0, 0.0));
    }
}
