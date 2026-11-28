//! Gummy windows: a purely visual spring model.
//! Every gummy window has four edge particles (left, top, right, bottom) that chase the
//! window's real edges on springs. Facing edges of neighbouring windows are tied together,
//! so pulling one window stretches the one next to it and then drags the third behind it.
//! The client never notices: only the picture is stretched (see `render.rs`).

use smithay::desktop::Window;

use crate::{
    config::{ROUTE_STRETCH, ROUTE_STRETCH_MAX, BORDER_WIDTH, GUMMY_DAMPING, GUMMY_FALLOFF, GUMMY_GRAB_LAG, GUMMY_LINK, GUMMY_STIFFNESS, HALO_PAD},
    state::{wd, Ferro},
};

/// Edge positions (world px) of the visual rect: left, top, right, bottom.
#[derive(Default, Clone, Copy, Debug)]
pub struct Jelly {
    pub e: [f64; 4],
    pub v: [f64; 4],
    pub live: bool,
}

/// Facing edges of two windows: (index of the window before, index of the one after, axis).
/// axis 0: `a` right edge (2) meets `b` left edge (0); axis 1: `a` bottom (3) meets `b` top (1).
pub fn neighbours(rects: &[[f64; 4]], max_gap: f64) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for (i, a) in rects.iter().enumerate() {
        for (j, b) in rects.iter().enumerate() {
            if i == j {
                continue;
            }
            let ov_y = a[3].min(b[3]) - a[1].max(b[1]);
            let ov_x = a[2].min(b[2]) - a[0].max(b[0]);
            let gx = b[0] - a[2];
            let gy = b[1] - a[3];
            if ov_y > 8.0 && (-2.0..=max_gap).contains(&gx) {
                out.push((i, j, 0));
            }
            if ov_x > 8.0 && (-2.0..=max_gap).contains(&gy) {
                out.push((i, j, 1));
            }
        }
    }
    out
}

impl Ferro {
    /// Visual rect (x0, y0, x1, y1 in world px) of a gummy window, if it has one.
    pub fn gummy_rect(&self, w: &Window) -> Option<(f64, f64, f64, f64)> {
        let d = wd(w);
        if !d.gummy.get() && d.route.get().is_none() {
            return None;
        }
        let j = d.jelly.borrow();
        j.live.then(|| (j.e[0], j.e[1], j.e[2], j.e[3]))
    }

    /// Alt+G: the focused window; Win+Alt+G: the focused window and its whole cluster.
    pub fn toggle_gummy(&mut self, cluster: bool) {
        let Some(w) = self.focused_window() else { return };
        let on = !wd(&w).gummy.get();
        let mut set = vec![w.clone()];
        if cluster {
            set.extend(self.cluster_of(&w));
        }
        for m in set {
            wd(&m).gummy.set(on);
            wd(&m).jelly.borrow_mut().live = false;
        }
        eprintln!("ferro-wc: gummy {}{}", if on { "on" } else { "off" }, if cluster { " (cluster)" } else { "" });
    }

    pub fn gummy_tick(&mut self, dt: f64) {
        let wins: Vec<Window> = self
            .space
            .elements()
            .filter(|w| wd(w).restore.get().is_none())
            .cloned()
            .collect();
        let springy = |w: &Window| wd(w).gummy.get() || wd(w).route.get().is_some();
        if !wins.iter().any(|w| springy(w)) {
            return;
        }
        let rects: Vec<[f64; 4]> = wins
            .iter()
            .map(|w| {
                let g = self.space.element_geometry(w).unwrap_or_default();
                [
                    g.loc.x as f64,
                    g.loc.y as f64,
                    (g.loc.x + g.size.w) as f64,
                    (g.loc.y + g.size.h) as f64,
                ]
            })
            .collect();
        let n = wins.len();
        let gummy: Vec<bool> = wins.iter().map(|w| springy(w)).collect();

        // where each edge wants to be: the real edge, plus the stretch of a flying window
        let mut tg = rects.clone();
        for i in 0..n {
            if let Some(r) = wd(&wins[i]).route.get() {
                let (w, h) = (rects[i][2] - rects[i][0], rects[i][3] - rects[i][1]);
                let lim = ROUTE_STRETCH_MAX;
                let ax = (0.5 * ROUTE_STRETCH * r.vel.0.abs()).min(lim * w * 0.5);
                let ay = (0.5 * ROUTE_STRETCH * r.vel.1.abs()).min(lim * h * 0.5);
                // longer along the motion, a little thinner across it (volume feels constant)
                tg[i][0] -= ax;
                tg[i][2] += ax;
                tg[i][1] -= ay;
                tg[i][3] += ay;
                tg[i][1] += ax * h / w.max(1.0) * 0.5;
                tg[i][3] -= ax * h / w.max(1.0) * 0.5;
                tg[i][0] += ay * w / h.max(1.0) * 0.5;
                tg[i][2] -= ay * w / h.max(1.0) * 0.5;
            }
        }

        // current edge positions: gummy windows use their particles, rigid ones the real rect
        let mut e = rects.clone();
        let mut v = vec![[0.0f64; 4]; n];
        for i in 0..n {
            if !gummy[i] {
                wd(&wins[i]).jelly.borrow_mut().live = false;
                continue;
            }
            let mut j = wd(&wins[i]).jelly.borrow_mut();
            if !j.live || (0..4).any(|k| (j.e[k] - rects[i][k]).abs() > 4000.0) {
                j.e = rects[i];
                j.v = [0.0; 4];
                j.live = true;
            }
            e[i] = j.e;
            v[i] = j.v;
        }

        let links = neighbours(&rects, (2 * HALO_PAD + 2 * BORDER_WIDTH) as f64);

        // how far each window is from the one being dragged (0 = the dragged one)
        let drag = self.drag_window().and_then(|d| wins.iter().position(|w| *w == d));
        let mut depth = vec![0usize; n];
        if let Some(s) = drag {
            depth = vec![usize::MAX; n];
            depth[s] = 0;
            let mut q = std::collections::VecDeque::from([s]);
            while let Some(i) = q.pop_front() {
                for &(a, b, _) in &links {
                    for (x, y) in [(a, b), (b, a)] {
                        if x == i && depth[y] == usize::MAX {
                            depth[y] = depth[i] + 1;
                            q.push_back(y);
                        }
                    }
                }
            }
            for d in depth.iter_mut().filter(|d| **d == usize::MAX) {
                *d = 1;
            }
        }
        let grab = self.seat.get_pointer().map(|p| p.current_location());

        // spring constants per edge
        let mut k = vec![[GUMMY_STIFFNESS; 4]; n];
        for i in 0..n {
            let (w, h) = (rects[i][2] - rects[i][0] + 1.0, rects[i][3] - rects[i][1] + 1.0);
            for (ed, ki) in k[i].iter_mut().enumerate() {
                *ki = if drag == Some(i) && depth[i] == 0 {
                    // the edge far from the grab lags behind: that is the stretch
                    let dist = match (ed, grab) {
                        (0 | 2, Some(g)) => ((rects[i][ed] - g.x).abs() / w).min(1.0),
                        (_, Some(g)) => ((rects[i][ed] - g.y).abs() / h).min(1.0),
                        _ => 0.5,
                    };
                    GUMMY_STIFFNESS / (1.0 + GUMMY_GRAB_LAG * dist)
                } else {
                    GUMMY_STIFFNESS / (1.0 + GUMMY_FALLOFF * depth[i] as f64)
                };
            }
        }

        let steps = ((dt / 0.008).ceil() as usize).clamp(1, 12);
        let h = dt / steps as f64;
        for _ in 0..steps {
            let mut f = vec![[0.0f64; 4]; n];
            for i in 0..n {
                if !gummy[i] {
                    continue;
                }
                for ed in 0..4 {
                    f[i][ed] = -k[i][ed] * (e[i][ed] - tg[i][ed]) - GUMMY_DAMPING * v[i][ed];
                }
            }
            for &(a, b, axis) in &links {
                let (ea, eb) = if axis == 0 { (2, 0) } else { (3, 1) };
                let rest = rects[b][eb] - rects[a][ea];
                let stretch = (e[b][eb] - e[a][ea]) - rest;
                let fl = GUMMY_LINK * stretch;
                if gummy[a] {
                    f[a][ea] += fl;
                }
                if gummy[b] {
                    f[b][eb] -= fl;
                }
            }
            for i in 0..n {
                if !gummy[i] {
                    continue;
                }
                for ed in 0..4 {
                    v[i][ed] += f[i][ed] * h;
                    e[i][ed] += v[i][ed] * h;
                }
            }
        }

        for i in 0..n {
            if !gummy[i] {
                continue;
            }
            let r = rects[i];
            // never squash below a quarter or stretch past triple the real size
            let (w, hh) = (r[2] - r[0], r[3] - r[1]);
            for (lo, hi, size) in [(0usize, 2usize, w), (1, 3, hh)] {
                for ed in [lo, hi] {
                    e[i][ed] = e[i][ed].clamp(r[ed] - size, r[ed] + size);
                }
                let min = 0.25 * size;
                if e[i][hi] - e[i][lo] < min {
                    let mid = 0.5 * (e[i][hi] + e[i][lo]);
                    e[i][lo] = mid - 0.5 * min;
                    e[i][hi] = mid + 0.5 * min;
                }
            }
            // at rest: snap, so an idle window is pixel-exact
            let calm = (0..4).all(|ed| (e[i][ed] - tg[i][ed]).abs() < 0.03 && v[i][ed].abs() < 0.2);
            if calm {
                e[i] = tg[i];
                v[i] = [0.0; 4];
            }
            let mut j = wd(&wins[i]).jelly.borrow_mut();
            j.e = e[i];
            j.v = v[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_neighbours_in_a_row() {
        let r = [[0.0, 0.0, 100.0, 100.0], [106.0, 0.0, 200.0, 100.0], [212.0, 10.0, 300.0, 90.0]];
        let l = neighbours(&r, 34.0);
        assert!(l.contains(&(0, 1, 0)));
        assert!(l.contains(&(1, 2, 0)));
        assert!(!l.iter().any(|&(a, b, _)| (a, b) == (0, 2)));
    }

    #[test]
    fn stacked_windows_link_vertically() {
        let r = [[0.0, 0.0, 100.0, 100.0], [0.0, 104.0, 100.0, 200.0]];
        assert_eq!(neighbours(&r, 34.0), vec![(0, 1, 1)]);
    }

    #[test]
    fn far_or_diagonal_windows_do_not_link() {
        let r = [[0.0, 0.0, 100.0, 100.0], [200.0, 0.0, 300.0, 100.0], [100.0, 100.0, 200.0, 200.0]];
        assert!(neighbours(&r, 34.0).is_empty());
    }
}
