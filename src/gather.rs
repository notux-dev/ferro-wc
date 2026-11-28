//! Gather (Alt+C): every window of the group flies to the focused window, overlapping freely
//! on the way; once they all arrived each finds a free spot around it. Jelly is off meanwhile.
//! Pressing the key again sends everything back to where it was.

use smithay::{desktop::Window, utils::Point};

use crate::{
    config::{BORDER_WIDTH, GATHER_FLY_TIME, GATHER_GAP, GATHER_SETTLE_TIME, GATHER_STAGGER},
    state::{wd, Ferro},
};

type Rect = (f64, f64, f64, f64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Fly,
    Settle,
    Gathered,
    Return,
}

struct Item {
    win: Window,
    orig: (f64, f64),
    from: (f64, f64),
    to: (f64, f64),
    gummy: bool,
    delay: f64,
    /// Turn when gathering started, turn now-ish, and where it turns to.
    ang_orig: f64,
    ang_from: f64,
    ang_to: f64,
}

/// `a` turned toward `b` by `p` (0..=1) along the short way round.
fn lerp_angle(a: f64, b: f64, p: f64) -> f64 {
    let (tau, pi) = (std::f64::consts::TAU, std::f64::consts::PI);
    let d = (b - a + pi).rem_euclid(tau) - pi;
    (a + d * p).rem_euclid(tau)
}

/// The quarter turn (0..4) nearest to `a`: tilted windows line up horizontally or vertically.
fn nearest_quarter(a: f64) -> u32 {
    ((a / std::f64::consts::FRAC_PI_2).round() as i64).rem_euclid(4) as u32
}

pub struct Gather {
    anchor: Window,
    phase: Phase,
    t: f64,
    items: Vec<Item>,
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn overlaps(a: Rect, b: Rect, gap: f64) -> bool {
    a.0 < b.2 + gap && b.0 < a.2 + gap && a.1 < b.3 + gap && b.1 < a.3 + gap
}

/// Top-left of the nearest free spot for a `w` x `h` window around `centre`,
/// preferring the direction `pref` (radians). `placed` are the rects already taken.
pub fn find_slot(placed: &[Rect], w: f64, h: f64, centre: (f64, f64), pref: f64, gap: f64) -> (f64, f64) {
    const ANGLES: i32 = 24;
    let mut r = 0.0;
    for _ in 0..600 {
        for k in 0..ANGLES {
            // 0, +1, -1, +2, -2 ... steps away from the preferred direction
            let step = (k + 1) / 2 * if k % 2 == 1 { 1 } else { -1 };
            let a = pref + step as f64 * std::f64::consts::TAU / ANGLES as f64;
            let (cx, cy) = (centre.0 + r * a.cos(), centre.1 + r * a.sin());
            let cand = (cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5);
            if !placed.iter().any(|p| overlaps(cand, *p, gap)) {
                return (cand.0, cand.1);
            }
        }
        r += 16.0;
    }
    (centre.0 - w * 0.5, centre.1 - h * 0.5)
}

/// Tidy packing: candidate spots sit flush against the edges of windows that are already
/// placed (aligned to their start, end or middle), so edges line up and no gaps are wasted.
/// The best spot is near the centre, on the side the window came from, and keeps the whole
/// pile about as wide-to-tall as the screen (`aspect`).
pub fn find_slot_smart(
    placed: &[Rect],
    w: f64,
    h: f64,
    centre: (f64, f64),
    pref: f64,
    gap: f64,
    aspect: f64,
) -> (f64, f64) {
    let mut best: Option<(f64, (f64, f64))> = None;
    let (mut bx0, mut by0, mut bx1, mut by1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in placed {
        bx0 = bx0.min(p.0);
        by0 = by0.min(p.1);
        bx1 = bx1.max(p.2);
        by1 = by1.max(p.3);
    }
    let mut consider = |x: f64, y: f64| {
        let cand = (x, y, x + w, y + h);
        if placed.iter().any(|p| overlaps(cand, *p, gap - 0.01)) {
            return;
        }
        let (cx, cy) = (x + w * 0.5, y + h * 0.5);
        let dist = (cx - centre.0).hypot(cy - centre.1);
        let dir = 1.0 - ((cy - centre.1).atan2(cx - centre.0) - pref).cos();
        let (x0, y0, x1, y1) = (bx0.min(x), by0.min(y), bx1.max(x + w), by1.max(y + h));
        let shape = ((x1 - x0) / (y1 - y0).max(1.0) / aspect).ln().abs();
        let cost = dist + 140.0 * dir + 320.0 * shape;
        if best.is_none_or(|(c, _)| cost < c) {
            best = Some((cost, (x, y)));
        }
    };
    for p in placed {
        let (pcx, pcy) = ((p.0 + p.2) * 0.5, (p.1 + p.3) * 0.5);
        for y in [p.1, p.3 - h, pcy - h * 0.5] {
            consider(p.2 + gap, y); // right of p
            consider(p.0 - gap - w, y); // left of p
        }
        for x in [p.0, p.2 - w, pcx - w * 0.5] {
            consider(x, p.3 + gap); // below p
            consider(x, p.1 - gap - h); // above p
        }
    }
    best.map(|b| b.1)
        .unwrap_or_else(|| find_slot(placed, w, h, centre, pref, gap))
}

impl Ferro {
    fn place(&mut self, w: &Window, p: (f64, f64)) {
        let d = wd(w);
        d.pos.set(Point::from(p));
        d.vel.set(Point::default());
        let loc = Point::from((p.0.round() as i32, p.1.round() as i32));
        if self.space.element_location(w) != Some(loc) {
            self.space.map_element(w.clone(), loc, false);
        }
    }

    fn release(&mut self, it: &Item) {
        let d = wd(&it.win);
        d.scripted.set(false);
        d.gummy.set(it.gummy);
        d.jelly.borrow_mut().live = false;
    }

    /// Alt+C: gather around the focused window, or send everything back.
    pub fn toggle_gather(&mut self) {
        if let Some(g) = self.gather.as_mut() {
            if g.phase == Phase::Return {
                return;
            }
            // back to where everything was, from wherever it is now
            let mut items = std::mem::take(&mut g.items);
            g.phase = Phase::Return;
            g.t = 0.0;
            for it in &mut items {
                if let Some(loc) = self.space.element_location(&it.win) {
                    it.from = (loc.x as f64, loc.y as f64);
                }
                it.to = it.orig;
                it.delay = 0.0;
                it.ang_from = wd(&it.win).angle.get();
                it.ang_to = it.ang_orig;
                let d = wd(&it.win);
                d.scripted.set(true);
                d.gummy.set(false);
            }
            self.gather.as_mut().unwrap().items = items;
            eprintln!("ferro-wc: gather off");
            return;
        }
        let Some(anchor) = self.focused_window() else { return };
        let Some(ag) = self.space.element_geometry(&anchor) else { return };
        let ac = (ag.loc.x as f64 + ag.size.w as f64 * 0.5, ag.loc.y as f64 + ag.size.h as f64 * 0.5);
        let mut items = Vec::new();
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            if w == anchor || wd(&w).restore.get().is_some() || wd(&w).route.get().is_some() {
                continue;
            }
            let Some(g) = self.space.element_geometry(&w) else { continue };
            let d = wd(&w);
            let from = (g.loc.x as f64, g.loc.y as f64);
            let to = (ac.0 - g.size.w as f64 * 0.5, ac.1 - g.size.h as f64 * 0.5);
            let ang = d.angle.get();
            items.push(Item {
                win: w.clone(),
                orig: from,
                from,
                to,
                gummy: d.gummy.get(),
                delay: 0.0,
                ang_orig: ang,
                ang_from: ang,
                ang_to: ang,
            });
            d.scripted.set(true);
            d.gummy.set(false);
            d.jelly.borrow_mut().live = false;
        }
        if items.is_empty() {
            return;
        }
        self.gather = Some(Gather { anchor, phase: Phase::Fly, t: 0.0, items });
        eprintln!("ferro-wc: gather on");
    }

    /// Hand a window back to the user (it was grabbed while being moved by us).
    pub fn gather_forget(&mut self, w: &Window) {
        if let Some(g) = self.gather.as_mut() {
            if let Some(i) = g.items.iter().position(|it| &it.win == w) {
                let it = g.items.remove(i);
                self.release(&it);
            }
        }
    }

    pub fn gather_tick(&mut self, dt: f64) {
        let Some(mut g) = self.gather.take() else { return };
        // windows closed in the meantime
        g.items.retain(|it| self.windows.contains(&it.win));
        g.t += dt;
        match g.phase {
            Phase::Fly => {
                let p = smooth(g.t / GATHER_FLY_TIME);
                for it in &g.items {
                    let pos = (it.from.0 + (it.to.0 - it.from.0) * p, it.from.1 + (it.to.1 - it.from.1) * p);
                    self.place(&it.win, pos);
                }
                if g.t >= GATHER_FLY_TIME {
                    self.assign_slots(&mut g);
                    g.phase = Phase::Settle;
                    g.t = 0.0;
                }
            }
            Phase::Settle => {
                let mut done = true;
                for it in &g.items {
                    let q = (g.t - it.delay) / GATHER_SETTLE_TIME;
                    done &= q >= 1.0;
                    let p = smooth(q);
                    let pos = (it.from.0 + (it.to.0 - it.from.0) * p, it.from.1 + (it.to.1 - it.from.1) * p);
                    self.place(&it.win, pos);
                    wd(&it.win).angle.set(lerp_angle(it.ang_from, it.ang_to, p));
                }
                if done {
                    for it in &g.items {
                        self.release(it);
                    }
                    g.phase = Phase::Gathered;
                }
            }
            Phase::Gathered => {}
            Phase::Return => {
                let p = smooth(g.t / GATHER_FLY_TIME);
                for it in &g.items {
                    let pos = (it.from.0 + (it.to.0 - it.from.0) * p, it.from.1 + (it.to.1 - it.from.1) * p);
                    self.place(&it.win, pos);
                    wd(&it.win).angle.set(lerp_angle(it.ang_from, it.ang_to, p));
                }
                if g.t >= GATHER_FLY_TIME {
                    for it in &g.items {
                        self.release(it);
                    }
                    return; // gather is over
                }
            }
        }
        // keep the state while there is anything to keep or animate
        if g.phase != Phase::Gathered || !g.items.is_empty() {
            self.gather = Some(g);
        }
    }

    /// Every window arrived on top of the anchor: give each one a free place around it.
    fn assign_slots(&mut self, g: &mut Gather) {
        let Some(ag) = self.space.element_geometry(&g.anchor) else { return };
        let gap = (2 * BORDER_WIDTH) as f64 + GATHER_GAP;
        let ac = (ag.loc.x as f64 + ag.size.w as f64 * 0.5, ag.loc.y as f64 + ag.size.h as f64 * 0.5);
        // the anchor stays as it is; if it is turned, its footprint is the turned box
        let mut placed: Vec<Rect> = vec![self.rotated_world_rect(&g.anchor).unwrap_or((
            ag.loc.x as f64,
            ag.loc.y as f64,
            (ag.loc.x + ag.size.w) as f64,
            (ag.loc.y + ag.size.h) as f64,
        ))];
        let aspect = self
            .space
            .outputs()
            .next()
            .and_then(|o| self.space.output_geometry(o))
            .map(|r| r.size.w as f64 / r.size.h.max(1) as f64)
            .unwrap_or(1.6);
        // big windows first (they set the layout), nearer ones first among equals
        let dist = |it: &Item| (it.orig.0 - ac.0).hypot(it.orig.1 - ac.1);
        let area = |s: &Self, it: &Item| {
            s.space.element_geometry(&it.win).map_or(0.0, |g| (g.size.w * g.size.h) as f64)
        };
        let mut order: Vec<usize> = (0..g.items.len()).collect();
        order.sort_by(|&a, &b| {
            area(self, &g.items[b])
                .total_cmp(&area(self, &g.items[a]))
                .then(dist(&g.items[a]).total_cmp(&dist(&g.items[b])))
        });
        for (n, i) in order.into_iter().enumerate() {
            let Some(geo) = self.space.element_geometry(&g.items[i].win) else { continue };
            let (w, h) = (geo.size.w as f64, geo.size.h as f64);
            let it = &mut g.items[i];
            // a turned window lines up with the nearest quarter turn; sideways ones are h x w
            let q = nearest_quarter(wd(&it.win).angle.get());
            let (fw, fh) = if q % 2 == 1 { (h, w) } else { (w, h) };
            let pref = (it.orig.1 + h * 0.5 - ac.1).atan2(it.orig.0 + w * 0.5 - ac.0);
            let slot = find_slot_smart(&placed, fw, fh, ac, pref, gap, aspect);
            placed.push((slot.0, slot.1, slot.0 + fw, slot.1 + fh));
            it.from = it.to; // where it arrived
            // the window turns about its centre, so its top-left is found from the footprint's centre
            it.to = (slot.0 + fw * 0.5 - w * 0.5, slot.1 + fh * 0.5 - h * 0.5);
            it.ang_from = wd(&it.win).angle.get();
            it.ang_to = q as f64 * std::f64::consts::FRAC_PI_2;
            it.delay = n as f64 * GATHER_STAGGER;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilted_windows_pick_the_nearest_quarter() {
        assert_eq!(nearest_quarter(0.3), 0);
        assert_eq!(nearest_quarter(1.2), 1);
        assert_eq!(nearest_quarter(std::f64::consts::PI + 0.1), 2);
        assert_eq!(nearest_quarter(6.2), 0);
    }

    #[test]
    fn angles_turn_the_short_way() {
        let tau = std::f64::consts::TAU;
        let a = lerp_angle(tau - 0.1, 0.1, 0.5);
        assert!(a < 1e-9 || (tau - a) < 1e-9);
    }

    fn clash(a: Rect, b: Rect) -> bool {
        overlaps(a, b, 0.0)
    }

    #[test]
    fn slots_never_overlap_and_stay_close() {
        let mut placed: Vec<Rect> = vec![(0.0, 0.0, 400.0, 300.0)];
        let centre = (200.0, 150.0);
        for i in 0..12 {
            let (w, h) = (200.0 + 20.0 * (i % 3) as f64, 150.0);
            let (x, y) = find_slot(&placed, w, h, centre, i as f64, 16.0);
            let r = (x, y, x + w, y + h);
            assert!(placed.iter().all(|p| !clash(r, *p)), "window {i} overlaps");
            placed.push(r);
        }
        // the 12th window is still within a few window sizes of the middle
        let last = placed.last().unwrap();
        assert!((last.0 - centre.0).abs() < 1500.0 && (last.1 - centre.1).abs() < 1500.0);
    }

    #[test]
    fn smart_packing_is_tight_and_clean() {
        let mut placed: Vec<Rect> = vec![(0.0, 0.0, 400.0, 300.0)];
        let centre = (200.0, 150.0);
        let mut area = 400.0 * 300.0;
        for i in 0..8 {
            let (w, h) = (200.0, 150.0);
            let (x, y) = find_slot_smart(&placed, w, h, centre, i as f64 * 0.8, 16.0, 1.6);
            let r = (x, y, x + w, y + h);
            assert!(placed.iter().all(|p| !overlaps(r, *p, 15.0)), "window {i} too close");
            placed.push(r);
            area += w * h;
        }
        let x0 = placed.iter().map(|r| r.0).fold(f64::MAX, f64::min);
        let x1 = placed.iter().map(|r| r.2).fold(f64::MIN, f64::max);
        let y0 = placed.iter().map(|r| r.1).fold(f64::MAX, f64::min);
        let y1 = placed.iter().map(|r| r.3).fold(f64::MIN, f64::max);
        let bbox = (x1 - x0) * (y1 - y0);
        assert!(bbox < 1.9 * area, "pile too loose: {bbox} vs {area}");
        let aspect = (x1 - x0) / (y1 - y0);
        assert!((0.8..2.8).contains(&aspect), "odd shape {aspect}");
    }

    #[test]
    fn prefers_the_given_direction() {
        let placed = vec![(0.0, 0.0, 400.0, 300.0)];
        let right = find_slot(&placed, 200.0, 100.0, (200.0, 150.0), 0.0, 16.0);
        let left = find_slot(&placed, 200.0, 100.0, (200.0, 150.0), std::f64::consts::PI, 16.0);
        assert!(right.0 > left.0);
    }
}
