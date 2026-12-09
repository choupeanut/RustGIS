//! A graticule step too fine for its frame is widened, not cut off (#4068).

use super::*;
use rustgis_map::layout::Grid;

/// The lines of a graticule over 0-40° each way: the longitudes of those up and the latitudes of
/// those across.
fn drawn(g: &Grid) -> (Vec<f64>, Vec<f64>) {
    let ext = Extent { min_x: 0.0, min_y: 0.0, max_x: 40.0, max_y: 40.0 };
    let mut lines = Vec::new();
    graticule_lines(g, ext, false, &mut lines);
    let at = |up: bool, f: fn(&Coord) -> f64| lines.iter().filter(|l| l.2 == up).filter_map(|l| l.0.first().map(f)).collect();
    (at(true, |c| c.x), at(false, |c| c.y))
}

#[test]
fn a_graticule_finer_than_its_frame_is_widened_not_cut_off() {
    // 0.01° over 40° is 4,000 lines each way; the first 200 reached only 2°.
    let (up, across) = drawn(&Grid { step: 0.01, ..Grid::default() });
    for (name, lines) in [("up", &up), ("across", &across)] {
        let top = lines.iter().copied().fold(f64::MIN, f64::max);
        assert!(top >= 39.0, "the lines {name} reach {top}° of 40°");
        assert!(lines.len() <= 200, "{} lines {name}", lines.len());
        assert!(lines.windows(2).all(|w| w[1] - w[0] > 0.01), "the lines {name} are widened");
    }
    // A step across of its own is widened on its own: the lines up keep theirs.
    let (up, across) = drawn(&Grid { step: 10.0, step_y: Some(0.005), ..Grid::default() });
    assert_eq!(up.len(), 5);
    assert!(across.iter().copied().fold(f64::MIN, f64::max) >= 39.0 && across.len() <= 400, "{}", across.len());
}

#[test]
fn a_widened_step_is_said_once_and_a_step_that_fits_is_not() {
    use rustgis_data::loss::LossCode;
    crate::approximations::take();
    drawn(&Grid { step: 0.25, step_y: Some(0.125), ..Grid::default() });
    assert!(crate::approximations::take().is_empty(), "steps that fit say nothing");
    // The lines up and across both widened, in two frames: one notice, naming the first step.
    drawn(&Grid { step: 0.01, ..Grid::default() });
    drawn(&Grid { step: 0.02, ..Grid::default() });
    let said = crate::approximations::take();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].loss, Some(LossCode::ChangedGridStep));
    assert!(said[0].text.contains("step of 0.01° is too fine") && said[0].text.contains("drawn at 1°"), "{}", said[0].text);
}

#[test]
fn hostile_graticule_steps_are_widened_within_the_caps() {
    // The finest step over the whole world, and a frame with no extent to speak of.
    let world = Extent { min_x: -180.0, min_y: -90.0, max_x: 180.0, max_y: 90.0 };
    for ext in [
        world,
        Extent { min_x: 0.0, min_y: 0.0, max_x: f64::INFINITY, max_y: 1.0 },
        Extent { min_x: 0.0, min_y: 0.0, max_x: 1e300, max_y: 1e300 },
    ] {
        let mut lines = Vec::new();
        graticule_lines(&Grid { step: 1e-300, step_y: Some(f64::MIN_POSITIVE), ..Grid::default() }, ext, false, &mut lines);
        assert!(lines.iter().filter(|l| l.2).count() <= 200 && lines.iter().filter(|l| !l.2).count() <= 400);
    }
    crate::approximations::take();
}

/// A graticule over a 1° wide, 40° tall frame: how many lines run up and across.
fn narrow(g: &Grid) -> (usize, usize) {
    let ext = Extent { min_x: 0.0, min_y: 0.0, max_x: 1.0, max_y: 40.0 };
    let mut lines = Vec::new();
    graticule_lines(g, ext, false, &mut lines);
    (lines.iter().filter(|l| l.2).count(), lines.iter().filter(|l| !l.2).count())
}

#[test]
fn each_way_of_a_graticule_with_a_step_across_is_widened_over_its_own_length() {
    use rustgis_data::loss::LossCode;
    crate::approximations::take();
    // 0.01° over the frame's 1° width is 101 lines, which fit; the 40° it is tall don't matter to them.
    assert_eq!(narrow(&Grid { step: 0.01, step_y: Some(1.0), ..Grid::default() }), (101, 41));
    assert!(crate::approximations::take().is_empty(), "nothing widened, nothing said");
    // Without a step across the lines keep one step both ways, widened over the longer side.
    let (up, across) = narrow(&Grid { step: 0.01, ..Grid::default() });
    assert!(up <= 41 && across <= 41, "{up} lines up, {across} across");
    let said = crate::approximations::take();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].loss, Some(LossCode::ChangedGridStep));
}
