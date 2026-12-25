//! Bend Lines: each line becomes an arc from its first vertex to its last, to the left of its
//! direction of travel, so lines there and back stay apart (#2523). The arc is a quadratic Bézier
//! curve in the run's plane: the analysis plane, or a projected system's own.
use super::*;
use crate::control::COORD_PACE_CHUNK;
use crate::convert::{from_plane, plane, run_plane, to_plane};

const TOOL: &str = "Bend Lines";
const MAX_VERTICES: u64 = 1000;

/// How each arc is made.
#[derive(Clone, Copy)]
struct Arc {
    /// Its height as a share of the straight distance between its ends.
    bulge: f64,
    /// Its vertices, the two ends among them.
    vertices: usize,
}

/// What a feature's parts became.
#[derive(Default)]
struct Counts {
    bent: usize,
    /// Bent parts that had more than two vertices.
    dropped: usize,
    /// Copied: no length between the ends.
    flat: usize,
    /// Copied: an end missing or infinite, or an arc past a pole.
    unbent: usize,
}

enum Bent {
    Arc(Vec<Coord>),
    Flat,
    Unbent,
}

pub(super) fn run(inp: &dyn Inputs, p: &Json) -> Result<ToolResult, String> {
    let ds = input(inp, p, "input")?;
    if ds.geometry_type != GeometryType::Polyline {
        return Err(format!("{TOOL} needs a line layer"));
    }
    let arc = arc_of(p)?;
    let width = ds.fields.len();
    let rows = rows(inp, p, "input", ds);
    check_memory(ds, &rows, arc.vertices)?;
    let mut out = copy_schema(ds, out_name(p, format!("{}_Bent", ds.name)), GeometryType::Polyline);
    (out.crs, out.crs_incomplete, out.zm_dropped) = (ds.crs, ds.crs_incomplete, ds.zm_dropped);
    let no_memory = |e: TryReserveError| format!("{TOOL}: not enough memory for the arcs: {e}");
    let mut total = Counts::default();
    let mut zm_dropped = 0usize;
    crate::control::begin(rows.len());
    let threads = crate::parallel::threads_for(rows.len(), PARALLEL_FEATURES);
    crate::parallel::try_map_runs_on(
        &rows,
        threads,
        || (),
        |_, _, &row| {
            crate::control::check()?;
            bend_geometry(ds.features.geometry(row), arc).map_err(String::from)
        },
        |&row, (geometry, counts): (Option<Geometry>, Counts)| {
            let Some(f) = ds.features.row(row) else { return Ok(()) };
            total.bent += counts.bent;
            total.dropped += counts.dropped;
            total.flat += counts.flat;
            total.unbent += counts.unbent;
            let shape = match geometry {
                Some(g) => {
                    zm_dropped += usize::from(f.zm().is_some());
                    Some(Shape::flat(g))
                }
                // As stored, its heights and measures too.
                None => f.try_shape().map_err(no_memory)?,
            };
            let mut attrs = Vec::new();
            attrs.try_reserve_exact(width).map_err(no_memory)?;
            for v in f.values().take(width) {
                attrs.push(try_clone_value(v).map_err(no_memory)?);
            }
            out.push_next_shape(shape, attrs);
            Ok(())
        },
    )?;

    let mut r = result(out, format!("{TOOL}: {} line(s) bent", total.bent))?;
    if total.flat > 0 {
        r.messages.push(format!("{TOOL}: {} line(s) with no length between their ends copied as they are", total.flat));
    }
    if total.unbent > 0 {
        r.messages.push(format!(
            "{TOOL}: {} line(s) copied as they are: an end is missing or infinite, or the arc would pass a pole",
            total.unbent
        ));
    }
    if total.dropped > 0 {
        r.losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedBentVertices,
            text: format!(
                "{TOOL}: {} line(s) with more than two vertices bent between their ends; the vertices between were left out",
                total.dropped
            ),
        });
    }
    r.losses.extend(crate::heights::dropped(TOOL, zm_dropped, "a bent line is made in x and y"));
    Ok(r)
}

/// The arcs `p` asks for; a parameter left blank is its default.
fn arc_of(p: &Json) -> Result<Arc, String> {
    let blank = |k: &str| match p.get(k) {
        None | Some(Json::Null) => true,
        Some(Json::String(t)) => t.trim().is_empty(),
        Some(_) => false,
    };
    let refused = |what: &str| rustgis_data::error::ErrorCode::InvalidParameter.message(format!("{TOOL}: {what}"));
    let bulge = if blank("bulge") {
        0.2
    } else {
        num(p, "bulge").filter(|b| *b > 0.0 && *b <= 1.0).ok_or_else(|| refused("Bulge must be a number above 0 and at most 1"))?
    };
    let vertices = if blank("vertices") {
        24
    } else {
        p.get("vertices")
            .and_then(whole_u64)
            .filter(|n| (3..=MAX_VERTICES).contains(n))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| refused("Vertices must be a whole number from 3 to 1000"))?
    };
    Ok(Arc { bulge, vertices })
}

/// Refuses, before anything is built, an output past the memory it may take.
fn check_memory(ds: &Dataset, rows: &[usize], vertices: usize) -> Result<(), String> {
    let u = |x: usize| u64::try_from(x).unwrap_or(u64::MAX);
    let width = ds.fields.len();
    // Each part twice: in the output and in its drawing cache.
    let part = |len: usize| {
        u(len.max(vertices))
            .saturating_mul(u(size_of::<Coord>()))
            .saturating_add(u(size_of::<Vec<Coord>>()) + ALLOCATION_OVERHEAD)
            .saturating_mul(2)
    };
    let mut need = 0u64;
    let mut pace = crate::control::Pace::default();
    for &row in rows {
        let Some(f) = ds.features.row(row) else { continue };
        let lines = match f.geometry() {
            Some(Geometry::Line(parts)) => parts.as_slice(),
            _ => &[],
        };
        if pace.stop(lines.len().saturating_add(width).saturating_add(1)) {
            return Err(crate::control::Cancelled.into());
        }
        let len = lines.iter().map(Vec::len).fold(0, usize::saturating_add);
        need = lines
            .iter()
            .fold(need, |need, l| need.saturating_add(part(l.len())))
            .saturating_add(point_bytes(f.values().take(width), width))
            .saturating_add(crate::heights::bytes(f.zm(), len));
    }
    let limit = u(max_buffer_bytes());
    let why = if need > limit {
        format!("more than the {} MiB they may use", limit >> 20)
    } else if !web_has_room(need) {
        "more than the browser can give now".to_string()
    } else {
        return Ok(());
    };
    Err(rustgis_data::error::ErrorCode::MemoryBudgetExceeded.message(format!(
        "{TOOL}: the arcs would need about {} MiB, {why}: use fewer vertices, or select fewer lines",
        need.div_ceil(1 << 20)
    )))
}

/// The geometry a feature's line becomes, each part bent between its own ends; `None` when no part
/// is bent, so the feature is kept as it is.
fn bend_geometry(g: Option<&Geometry>, arc: Arc) -> Result<(Option<Geometry>, Counts), crate::control::Cancelled> {
    let mut counts = Counts::default();
    let Some(Geometry::Line(parts)) = g else { return Ok((None, counts)) };
    let mut arcs = Vec::with_capacity(parts.len());
    let mut pace = crate::control::Pace::default();
    for part in parts {
        if pace.stop(arc.vertices) {
            return Err(crate::control::Cancelled);
        }
        arcs.push(match bend(part, arc) {
            Bent::Arc(line) => {
                counts.bent += 1;
                counts.dropped += usize::from(part.len() > 2);
                Some(line)
            }
            Bent::Flat => {
                counts.flat += 1;
                None
            }
            Bent::Unbent => {
                counts.unbent += 1;
                None
            }
        });
    }
    if counts.bent == 0 {
        return Ok((None, counts));
    }
    let mut lines = Vec::with_capacity(parts.len());
    for (line, part) in arcs.into_iter().zip(parts) {
        lines.push(match line {
            Some(line) => line,
            None => {
                let mut copy = Vec::with_capacity(part.len());
                for chunk in part.chunks(COORD_PACE_CHUNK) {
                    if pace.stop(chunk.len()) {
                        return Err(crate::control::Cancelled);
                    }
                    copy.extend_from_slice(chunk);
                }
                copy
            }
        });
    }
    Ok((Some(Geometry::Line(lines)), counts))
}

/// The arc from a part's first vertex to its last. Its ends are those vertices as they are (one
/// across the antimeridian a turn on, so the arc goes the short way).
fn bend(part: &[Coord], arc: Arc) -> Bent {
    let (Some(&a), Some(&end)) = (part.first(), part.last()) else { return Bent::Flat };
    if part.len() < 2 {
        return Bent::Flat;
    }
    if !a.is_finite() || !end.is_finite() {
        return Bent::Unbent;
    }
    let lonlat = plane() == crate::convert::Plane::Analysis;
    let mut b = end;
    if lonlat {
        if a.y.abs() > 90.0 || b.y.abs() > 90.0 {
            return if a == b { Bent::Flat } else { Bent::Unbent };
        }
        if (b.x - a.x).abs() > 180.0 {
            b.x = a.x + rustgis_geom::fold_lon(b.x - a.x);
        }
    }
    if a == b {
        return Bent::Flat;
    }
    // Left of travel on the ground: a system whose axes are swapped (x north, y east) mirrors its
    // plane.
    let [(xe, xn), (ye, yn)] = run_plane().axes;
    let lift = arc.bulge * (xe * yn - xn * ye).signum();
    let (from, to) = (to_plane(a), to_plane(b));
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    // Where the analysis plane puts the poles.
    let pole = if lonlat { to_plane(Coord::new(0.0, 90.0)).y } else { f64::INFINITY };
    let last = arc.vertices.saturating_sub(1);
    let mut line = Vec::with_capacity(arc.vertices);
    line.push(a);
    for k in 1..last {
        let t = k as f64 / last as f64;
        let h = 4.0 * t * (1.0 - t) * lift;
        let p = Coord::new(from.x + t * dx - h * dy, from.y + t * dy + h * dx);
        if !p.is_finite() || p.y.abs() > pole {
            return Bent::Unbent;
        }
        line.push(from_plane(p));
    }
    line.push(b);
    Bent::Arc(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{Plane, RunPlane, install};

    #[test]
    fn a_plane_with_swapped_axes_still_bends_left_on_the_ground() {
        // x north, y east.
        let _plane = install(RunPlane { plane: Plane::Own, unit_m: 1.0, axes: [(0.0, 1.0), (1.0, 0.0)] });
        // Heading east (up y): left is north (up x).
        let Bent::Arc(line) = bend(&[Coord::new(0.0, 0.0), Coord::new(0.0, 10.0)], Arc { bulge: 0.5, vertices: 3 }) else {
            panic!("expected an arc")
        };
        assert_eq!(line, [Coord::new(0.0, 0.0), Coord::new(5.0, 5.0), Coord::new(0.0, 10.0)]);
    }
}
