//! Grid-based orthogonal maze router (A* with bend, crossing and overlap
//! costs). Every wire produced is a sequence of horizontal/vertical segments.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub type Cell = (i32, i32);

const DX: [i32; 4] = [1, 0, -1, 0];
const DY: [i32; 4] = [0, 1, 0, -1];
/// Direction index of "east" (left-to-right), the direction every wire
/// leaves a source pin and enters a sink pin.
pub const EAST: u8 = 0;

const BEND: u32 = 6;
const CROSS: u32 = 4;
const OVERLAP: u32 = 400;
const BEND_ON_OTHER: u32 = 400;
const NEAR_BOX: u32 = 2;
const PARALLEL: u32 = 1;
const MAX_POPS: usize = 4_000_000;

pub struct Grid {
    pub w: i32,
    pub h: i32,
    blocked: Vec<bool>,
    near: Vec<bool>,
    occ_h: Vec<i32>,
    occ_v: Vec<i32>,
    dist: Vec<u32>,
    prev: Vec<u32>,
    stamp: Vec<u32>,
    generation: u32,
}

impl Grid {
    pub fn new(w: i32, h: i32) -> Self {
        let n = (w.max(1) * h.max(1)) as usize;
        Self {
            w,
            h,
            blocked: vec![false; n],
            near: vec![false; n],
            occ_h: vec![-1; n],
            occ_v: vec![-1; n],
            dist: vec![u32::MAX; n * 4],
            prev: vec![u32::MAX; n * 4],
            stamp: vec![0; n * 4],
            generation: 0,
        }
    }

    fn idx(&self, (x, y): Cell) -> Option<usize> {
        (x >= 0 && y >= 0 && x < self.w && y < self.h).then(|| (y * self.w + x) as usize)
    }

    /// Block an inclusive cell rectangle. `keep_clear` marks the ring
    /// around it as "near a box" so wires prefer not to hug it.
    pub fn block_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, keep_clear: bool) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                if let Some(i) = self.idx((x, y)) {
                    self.blocked[i] = true;
                }
            }
        }
        if keep_clear {
            for y in y0 - 1..=y1 + 1 {
                for x in x0 - 1..=x1 + 1 {
                    if let Some(i) = self.idx((x, y)) {
                        self.near[i] = true;
                    }
                }
            }
        }
    }

    /// True if no other net runs through cell `c`.
    pub fn free_of_others(&self, c: Cell, net: i32) -> bool {
        self.idx(c).is_some_and(|i| !self.other(self.occ_h[i], net) && !self.other(self.occ_v[i], net))
    }

    fn other(&self, occ: i32, net: i32) -> bool {
        occ >= 0 && occ != net
    }

    /// Route from any of `starts` to `goal`, arriving at `goal` moving east.
    /// A start with `Some(dir)` must leave in that direction; `None` may
    /// leave in any direction (used to branch off an existing net tree).
    pub fn route(&mut self, net: i32, starts: &[(Cell, Option<u8>)], goal: Cell) -> Option<Vec<Cell>> {
        let gi = self.idx(goal)?;
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.stamp.fill(0);
            self.generation = 1;
        }
        let generation = self.generation;
        let h = |c: Cell| ((c.0 - goal.0).abs() + (c.1 - goal.1).abs()) as u32;
        let mut heap: BinaryHeap<Reverse<(u32, u32, u32)>> = BinaryHeap::new();

        for &(c, dir) in starts {
            let Some(ci) = self.idx(c) else { continue };
            let dirs: &[u8] = match dir {
                Some(d) => &[d][..],
                None => &[0, 1, 2, 3][..],
            };
            for &d in dirs {
                // Starting "in" direction d means the first move is d (no bend).
                let s = (ci * 4 + d as usize) as u32;
                self.stamp[s as usize] = generation;
                self.dist[s as usize] = 0;
                self.prev[s as usize] = u32::MAX;
                heap.push(Reverse((h(c), 0, s)));
            }
        }

        let mut pops = 0usize;
        while let Some(Reverse((_, g, s))) = heap.pop() {
            let si = s as usize;
            if self.stamp[si] == generation && self.dist[si] < g {
                continue;
            }
            let ci = si / 4;
            let d = (si % 4) as u8;
            if ci == gi {
                return Some(self.reconstruct(s));
            }
            pops += 1;
            if pops > MAX_POPS {
                return None;
            }
            let c = ((ci as i32) % self.w, (ci as i32) / self.w);
            let bend_here_bad =
                self.other(self.occ_h[ci], net) || self.other(self.occ_v[ci], net);
            for nd in 0..4u8 {
                if nd == (d + 2) % 4 {
                    continue;
                }
                let n = (c.0 + DX[nd as usize], c.1 + DY[nd as usize]);
                let Some(ni) = self.idx(n) else { continue };
                let is_goal = ni == gi;
                if is_goal && nd != EAST {
                    continue;
                }
                if self.blocked[ni] && !is_goal {
                    continue;
                }
                let mut cost = 1;
                if nd != d {
                    cost += BEND;
                    if bend_here_bad {
                        cost += BEND_ON_OTHER;
                    }
                }
                let horiz = nd % 2 == 0;
                let (same, perp) = if horiz {
                    (self.occ_h[ni], self.occ_v[ni])
                } else {
                    (self.occ_v[ni], self.occ_h[ni])
                };
                if self.other(same, net) {
                    cost += OVERLAP;
                }
                if self.other(perp, net) {
                    cost += CROSS;
                }
                if self.near[ni] && !is_goal {
                    cost += NEAR_BOX;
                }
                // Keep parallel tracks one cell apart.
                let (a, b) = if horiz {
                    ((n.0, n.1 - 1), (n.0, n.1 + 1))
                } else {
                    ((n.0 - 1, n.1), (n.0 + 1, n.1))
                };
                for side in [a, b] {
                    if let Some(j) = self.idx(side) {
                        let o = if horiz { self.occ_h[j] } else { self.occ_v[j] };
                        if self.other(o, net) {
                            cost += PARALLEL;
                        }
                    }
                }
                let ng = g + cost;
                let ns = ni * 4 + nd as usize;
                if self.stamp[ns] != generation || ng < self.dist[ns] {
                    self.stamp[ns] = generation;
                    self.dist[ns] = ng;
                    self.prev[ns] = s;
                    heap.push(Reverse((ng + h(n), ng, ns as u32)));
                }
            }
        }
        None
    }

    fn reconstruct(&self, mut s: u32) -> Vec<Cell> {
        let mut cells = Vec::new();
        loop {
            let ci = (s / 4) as i32;
            cells.push((ci % self.w, ci / self.w));
            let p = self.prev[s as usize];
            if p == u32::MAX {
                break;
            }
            s = p;
        }
        cells.reverse();
        cells
    }

    /// Record a routed path as occupied by `net`.
    pub fn commit(&mut self, net: i32, path: &[Cell]) {
        for w in path.windows(2) {
            let horiz = w[0].1 == w[1].1;
            for c in [w[0], w[1]] {
                if let Some(i) = self.idx(c) {
                    if horiz {
                        self.occ_h[i] = net;
                    } else {
                        self.occ_v[i] = net;
                    }
                }
            }
        }
    }
}

/// Reduce a cell path to its corner points.
pub fn corners(path: &[Cell]) -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    for &c in path {
        if out.len() >= 2 {
            let a = out[out.len() - 2];
            let b = out[out.len() - 1];
            let collinear = (a.0 == b.0 && b.0 == c.0) || (a.1 == b.1 && b.1 == c.1);
            if collinear {
                *out.last_mut().unwrap() = c;
                continue;
            }
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_orthogonal(p: &[Cell]) -> bool {
        p.windows(2).all(|w| (w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs() == 1)
    }

    #[test]
    fn routes_around_obstacle_and_avoids_overlap() {
        let mut g = Grid::new(30, 20);
        g.block_rect(10, 5, 15, 14, true);
        // Source pin at (2,10) facing east, sink pin at (25,10) entered eastward.
        g.block_rect(2, 10, 2, 10, false);
        g.block_rect(25, 10, 25, 10, false);
        let p = g.route(0, &[((2, 10), Some(EAST))], (25, 10)).unwrap();
        assert!(is_orthogonal(&p));
        assert_eq!(*p.last().unwrap(), (25, 10));
        assert!(p.iter().all(|&(x, y)| !(10..=15).contains(&x) || !(5..=14).contains(&y)));
        g.commit(0, &p);
        let c = corners(&p);
        assert!(c.len() <= 6, "too many bends: {c:?}");

        // A second net between similar points must not reuse the same track.
        g.block_rect(2, 11, 2, 11, false);
        g.block_rect(25, 11, 25, 11, false);
        let q = g.route(1, &[((2, 11), Some(EAST))], (25, 11)).unwrap();
        let shared = q[1..q.len() - 1].iter().filter(|c| p.contains(c)).count();
        assert!(shared <= 2, "nets overlap on {shared} cells");
    }

    #[test]
    fn corners_simplifies() {
        let p = vec![(0, 0), (1, 0), (2, 0), (2, 1), (2, 2), (3, 2)];
        assert_eq!(corners(&p), vec![(0, 0), (2, 0), (2, 2), (3, 2)]);
    }
}
