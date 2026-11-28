//! Halo: one plain outline around a whole cluster of linked windows.
//! The outline is the outer boundary of the union of the windows' padded rects
//! (holes are filled, so pockets between windows never produce inner lines).

/// A straight piece of outline in world px; `out` is the side the line is drawn on
/// (-1 = left/up of the edge, +1 = right/down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seg {
    pub horizontal: bool,
    /// Fixed coordinate (y for horizontal, x for vertical).
    pub at: i32,
    pub from: i32,
    pub to: i32,
    pub out: i32,
    /// Extend the line past its start / end to close a convex corner.
    pub ext0: bool,
    pub ext1: bool,
}

/// Outline of the union of `rects` (x0, y0, x1, y1), each grown by `pad`.
pub fn contour(rects: &[(i32, i32, i32, i32)], pad: i32) -> Vec<Seg> {
    let g: Vec<_> = rects
        .iter()
        .map(|&(x0, y0, x1, y1)| (x0 - pad, y0 - pad, x1 + pad, y1 + pad))
        .collect();
    let mut xs: Vec<i32> = g.iter().flat_map(|r| [r.0, r.2]).collect();
    let mut ys: Vec<i32> = g.iter().flat_map(|r| [r.1, r.3]).collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    if xs.len() < 2 || ys.len() < 2 {
        return Vec::new();
    }
    let (nx, ny) = (xs.len() - 1, ys.len() - 1);
    // padded grid: index 0 and n+1 are the empty margin
    let (w, h) = (nx + 2, ny + 2);
    let mut filled = vec![false; w * h];
    for i in 0..nx {
        for j in 0..ny {
            let (cx, cy) = (xs[i], ys[j]);
            if g.iter().any(|r| r.0 <= cx && cx < r.2 && r.1 <= cy && cy < r.3) {
                filled[(j + 1) * w + i + 1] = true;
            }
        }
    }
    // flood the outside from the margin; whatever is not reached is inside (fills holes)
    let mut outside = vec![false; w * h];
    let mut stack = vec![(0usize, 0usize)];
    outside[0] = true;
    while let Some((i, j)) = stack.pop() {
        let mut go = |a: usize, b: usize| {
            if !filled[b * w + a] && !outside[b * w + a] {
                outside[b * w + a] = true;
                stack.push((a, b));
            }
        };
        if i > 0 {
            go(i - 1, j);
        }
        if i + 1 < w {
            go(i + 1, j);
        }
        if j > 0 {
            go(i, j - 1);
        }
        if j + 1 < h {
            go(i, j + 1);
        }
    }
    let inside = |i: usize, j: usize| !outside[j * w + i];

    let mut raw: Vec<Seg> = Vec::new();
    for i in 1..=nx {
        for j in 1..=ny {
            if !inside(i, j) {
                continue;
            }
            let (x0, x1, y0, y1) = (xs[i - 1], xs[i], ys[j - 1], ys[j]);
            if !inside(i - 1, j) {
                raw.push(Seg { horizontal: false, at: x0, from: y0, to: y1, out: -1, ext0: false, ext1: false });
            }
            if !inside(i + 1, j) {
                raw.push(Seg { horizontal: false, at: x1, from: y0, to: y1, out: 1, ext0: false, ext1: false });
            }
            if !inside(i, j - 1) {
                raw.push(Seg { horizontal: true, at: y0, from: x0, to: x1, out: -1, ext0: false, ext1: false });
            }
            if !inside(i, j + 1) {
                raw.push(Seg { horizontal: true, at: y1, from: x0, to: x1, out: 1, ext0: false, ext1: false });
            }
        }
    }
    // merge neighbours that continue each other
    raw.sort_by_key(|s| (s.horizontal, s.out, s.at, s.from));
    let mut out: Vec<Seg> = Vec::new();
    for s in raw {
        match out.last_mut() {
            Some(l) if l.horizontal == s.horizontal && l.out == s.out && l.at == s.at && l.to == s.from => {
                l.to = s.to
            }
            _ => out.push(s),
        }
    }
    // a line only grows past its end where the outline turns outwards (a convex corner)
    let snapshot = out.clone();
    for s in out.iter_mut() {
        let turns = |end: i32, sign: i32| {
            snapshot.iter().any(|o| {
                o.horizontal != s.horizontal && o.at == end && o.out == sign && (o.from == s.at || o.to == s.at)
            })
        };
        s.ext0 = turns(s.from, -1);
        s.ext1 = turns(s.to, 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(c: &[Seg], horizontal: bool, at: i32, from: i32, to: i32, out: i32) -> bool {
        c.iter()
            .any(|s| s.horizontal == horizontal && s.at == at && s.from == from && s.to == to && s.out == out)
    }

    #[test]
    fn single_rect_has_four_sides() {
        let c = contour(&[(0, 0, 100, 50)], 10);
        assert_eq!(c.len(), 4);
        assert!(has(&c, true, -10, -10, 110, -1));
        assert!(has(&c, false, 110, -10, 60, 1));
    }

    #[test]
    fn corners_extend_only_when_convex() {
        let c = contour(&[(0, 0, 100, 100), (100, 0, 200, 40)], 10);
        let convex = c.iter().filter(|s| s.ext0).count() + c.iter().filter(|s| s.ext1).count();
        // 6-sided outline: 5 convex corners and 1 concave, each corner touches two sides
        assert_eq!(convex, 10);
    }

    #[test]
    fn two_side_by_side_share_no_inner_line() {
        // padded rects overlap, so the union is one wide box
        let c = contour(&[(0, 0, 100, 100), (100, 0, 200, 100)], 10);
        assert_eq!(c.len(), 4);
        assert!(has(&c, true, -10, -10, 210, -1));
    }

    #[test]
    fn different_heights_make_a_step() {
        let c = contour(&[(0, 0, 100, 100), (100, 0, 200, 40)], 10);
        assert_eq!(c.len(), 6); // an L-ish shape: 6 sides
    }

    #[test]
    fn holes_are_filled() {
        // four windows around an empty 20x20 pocket: pad closes/fills it, no inner outline
        let r = [(0, 0, 100, 100), (120, 0, 220, 100), (0, 120, 100, 220), (120, 120, 220, 220)];
        let c = contour(&r, 15);
        assert!(c.iter().all(|s| s.out != 0));
        assert_eq!(c.len(), 4);
    }
}
