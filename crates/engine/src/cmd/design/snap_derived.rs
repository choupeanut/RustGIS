//! Snap targets worked out from shapes rather than stored in them (#4876): the middle of an edge,
//! where two edges cross, the center and quadrant points of a circle, a polygon's centroid. All in
//! map coordinates, and every result is finite or left out. Snapping asks on every pointer move, so
//! each piece is bounded: crossings look at [`MAX_EDGES_IN_REACH`] edges, a circle has
//! [`CIRCLE_POINTS`] points.

use rustgis_geom::Coord;

/// The most edges within reach of the pointer that are tested against each other for crossings
/// (at most 32,640 pairs). With more, that query finds no crossing; the other targets still work.
pub(super) const MAX_EDGES_IN_REACH: usize = 256;

/// A ring with a count of points outside this is never taken for a circle. Edit › Features ›
/// Circle makes 32 to 2,048.
pub(super) const CIRCLE_POINTS: std::ops::RangeInclusive<usize> = 16..=4096;

/// How far a ring's points may lie from their mean distance to its center, as a fraction of it.
const ROUND: f64 = 1e-3;

/// The edges within the snapping tolerance of the pointer, for finding where two cross.
pub(super) struct Reach {
    pointer: Coord,
    tolerance: f64,
    edges: Vec<(Coord, Coord)>,
    /// More edges than [`MAX_EDGES_IN_REACH`]: no crossing is looked for.
    over: bool,
}

impl Reach {
    pub(super) fn new(pointer: Coord, tolerance: f64) -> Reach {
        Reach { pointer, tolerance, edges: Vec::new(), over: false }
    }

    /// Keeps the edge `a`-`b` when it passes within the tolerance of the pointer's box.
    pub(super) fn add(&mut self, a: Coord, b: Coord) {
        let (p, t) = (self.pointer, self.tolerance);
        let near = |lo: f64, hi: f64, at: f64| lo.min(hi) - t <= at && at <= lo.max(hi) + t;
        if self.over || !near(a.x, b.x, p.x) || !near(a.y, b.y, p.y) {
            return;
        }
        if self.edges.len() >= MAX_EDGES_IN_REACH {
            self.over = true;
            self.edges = Vec::new();
        } else {
            self.edges.push((a, b));
        }
    }

    /// Calls `visit` with each place two of the edges kept cross.
    pub(super) fn crossings(&self, mut visit: impl FnMut(Coord)) {
        for (i, (a, b)) in self.edges.iter().enumerate() {
            for (c, d) in self.edges.iter().skip(i + 1) {
                // Edges that share an end meet at a vertex, which the vertex target already gives.
                if a == c || a == d || b == c || b == d {
                    continue;
                }
                if let Some(at) = cross(*a, *b, *c, *d) {
                    visit(at);
                }
            }
        }
    }
}

/// Where the segments `a`-`b` and `c`-`d` cross, if they do: not parallel, within both.
fn cross(a: Coord, b: Coord, c: Coord, d: Coord) -> Option<Coord> {
    let (r, s) = ((b.x - a.x, b.y - a.y), (d.x - c.x, d.y - c.y));
    let turn = |u: (f64, f64), v: (f64, f64)| u.0 * v.1 - u.1 * v.0;
    let den = turn(r, s);
    if !den.is_finite() || den.abs() <= 1e-12 * r.0.hypot(r.1) * s.0.hypot(s.1) {
        return None;
    }
    let q = (c.x - a.x, c.y - a.y);
    let (t, u) = (turn(q, s) / den, turn(q, r) / den);
    if !((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)) {
        return None;
    }
    let at = Coord::new(a.x + t * r.0, a.y + t * r.1);
    (at.x.is_finite() && at.y.is_finite()).then_some(at)
}

/// The middle of the segment `a`-`b`.
pub(super) fn middle(a: Coord, b: Coord) -> Coord {
    Coord::new(a.x / 2.0 + b.x / 2.0, a.y / 2.0 + b.y / 2.0)
}

/// The signed area and the centroid of a ring (closed or not), from its first point.
fn ring_area(ring: &[Coord]) -> Option<(f64, Coord)> {
    let o = *ring.first()?;
    let (mut twice, mut cx, mut cy) = (0.0, 0.0, 0.0);
    for (i, p) in ring.iter().enumerate() {
        let q = ring.get((i + 1) % ring.len())?;
        let (px, py, qx, qy) = (p.x - o.x, p.y - o.y, q.x - o.x, q.y - o.y);
        let w = px * qy - qx * py;
        twice += w;
        cx += (px + qx) * w;
        cy += (py + qy) * w;
    }
    let area = twice / 2.0;
    let at = Coord::new(o.x + cx / (6.0 * area), o.y + cy / (6.0 * area));
    (area.is_finite() && area != 0.0 && at.x.is_finite() && at.y.is_finite()).then_some((area, at))
}

/// The centroid of a polygon: its outer ring (the first) less its holes. `None` when it has no
/// area.
pub(super) fn centroid(rings: &[Vec<Coord>]) -> Option<Coord> {
    let (outer, holes) = rings.split_first()?;
    let (area, at) = ring_area(outer)?;
    let (mut total, mut x, mut y) = (area.abs(), at.x * area.abs(), at.y * area.abs());
    for hole in holes {
        if let Some((a, c)) = ring_area(hole) {
            total -= a.abs();
            x -= c.x * a.abs();
            y -= c.y * a.abs();
        }
    }
    let at = Coord::new(x / total, y / total);
    (total.is_finite() && total > 0.0 && at.x.is_finite() && at.y.is_finite()).then_some(at)
}

/// The center and radius of a ring that is a circle on the map: [`CIRCLE_POINTS`] points, each
/// within a thousandth of the mean distance from the ring's centroid, and none far round the
/// center from the next (a square, a triangle or a sliver is not a circle).
pub(super) fn circle(ring: &[Coord]) -> Option<(Coord, f64)> {
    let ring = match (ring.first(), ring.last()) {
        (Some(f), Some(l)) if ring.len() > 1 && f == l => ring.get(..ring.len() - 1)?,
        _ => ring,
    };
    if !CIRCLE_POINTS.contains(&ring.len()) || ring.iter().any(|p| !(p.x.is_finite() && p.y.is_finite())) {
        return None;
    }
    let (_, center) = ring_area(ring)?;
    let radii: Vec<f64> = ring.iter().map(|p| (p.x - center.x).hypot(p.y - center.y)).collect();
    let mean = radii.iter().sum::<f64>() / radii.len() as f64;
    if !(mean.is_finite() && mean > 0.0) || radii.iter().any(|r| (r - mean).abs() > ROUND * mean) {
        return None;
    }
    let steady = ring.iter().zip(ring.iter().cycle().skip(1)).all(|(p, q)| {
        let (u, v) = ((p.x - center.x, p.y - center.y), (q.x - center.x, q.y - center.y));
        let (dot, turn) = (u.0 * v.0 + u.1 * v.1, u.0 * v.1 - u.1 * v.0);
        dot > 0.0 && turn.abs() <= dot
    });
    steady.then_some((center, mean))
}

/// The points east, north, west and south of `center` on a circle of `radius`.
pub(super) fn quadrants(center: Coord, radius: f64) -> [Coord; 4] {
    [
        Coord::new(center.x + radius, center.y),
        Coord::new(center.x, center.y + radius),
        Coord::new(center.x - radius, center.y),
        Coord::new(center.x, center.y - radius),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(n: usize, r: f64, at: (f64, f64)) -> Vec<Coord> {
        let mut v: Vec<Coord> = (0..n)
            .map(|i| {
                let a = i as f64 * std::f64::consts::TAU / n as f64;
                Coord::new(at.0 + r * a.cos(), at.1 + r * a.sin())
            })
            .collect();
        v.push(v[0]);
        v
    }

    #[test]
    fn a_round_ring_is_a_circle_and_other_shapes_are_not() {
        let (c, r) = circle(&ring(64, 10., (5., 7.))).unwrap();
        assert!((c.x - 5.).abs() < 1e-9 && (c.y - 7.).abs() < 1e-9 && (r - 10.).abs() < 1e-9, "{c:?} {r}");
        assert!(circle(&ring(12, 10., (0., 0.))).is_none(), "too few points");
        assert!(circle(&ring(5000, 10., (0., 0.))).is_none(), "too many points");
        let square: Vec<Coord> = [(0., 0.), (9., 0.), (9., 9.), (0., 9.), (0., 0.)].map(|(x, y)| Coord::new(x, y)).to_vec();
        assert!(circle(&square).is_none());
        let ellipse: Vec<Coord> = ring(64, 10., (0., 0.)).iter().map(|p| Coord::new(p.x * 1.5, p.y)).collect();
        assert!(circle(&ellipse).is_none());
        let mut bad = ring(64, 10., (0., 0.));
        bad[3] = Coord::new(f64::NAN, 0.);
        assert!(circle(&bad).is_none());
        assert!(circle(&[]).is_none() && circle(&[Coord::new(0., 0.)]).is_none());
    }

    #[test]
    fn a_polygon_centroid_leaves_out_its_holes() {
        let square = |x: f64, y: f64, s: f64| {
            vec![Coord::new(x, y), Coord::new(x + s, y), Coord::new(x + s, y + s), Coord::new(x, y + s), Coord::new(x, y)]
        };
        let c = centroid(&[square(0., 0., 10.)]).unwrap();
        assert!((c.x - 5.).abs() < 1e-12 && (c.y - 5.).abs() < 1e-12);
        // A hole toward the lower left pulls the centroid to the upper right.
        let c = centroid(&[square(0., 0., 10.), square(1., 1., 4.)]).unwrap();
        assert!(c.x > 5. && c.y > 5. && (c.x - c.y).abs() < 1e-9, "{c:?}");
        assert!(centroid(&[vec![Coord::new(0., 0.), Coord::new(1., 1.), Coord::new(2., 2.), Coord::new(0., 0.)]]).is_none(), "no area");
        assert!(centroid(&[]).is_none());
    }

    #[test]
    fn two_segments_cross_once_or_not_at_all() {
        let p = |x: f64, y: f64| Coord::new(x, y);
        assert_eq!(cross(p(0., 0.), p(10., 10.), p(0., 10.), p(10., 0.)), Some(p(5., 5.)));
        assert!(cross(p(0., 0.), p(1., 0.), p(0., 1.), p(1., 1.)).is_none(), "parallel");
        assert!(cross(p(0., 0.), p(4., 0.), p(2., 0.), p(8., 0.)).is_none(), "collinear");
        assert!(cross(p(0., 0.), p(1., 1.), p(5., 0.), p(5., 9.)).is_none(), "apart");
        assert!(cross(p(0., 0.), p(1e308, 1e308), p(0., 1e308), p(1e308, -1e308)).is_none(), "overflow");
    }
}
