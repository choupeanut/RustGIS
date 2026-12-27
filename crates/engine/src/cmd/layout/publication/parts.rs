//! The parts of a publication a call can leave out or set up (#3094): `"none"`, or an object of
//! the options its element takes elsewhere.

use super::*;
use crate::render::layout::{MAX_MEASURED_LINES, nice_step};
use rustgis_data::raster::Crs;
use rustgis_data::raster::wkt::utm_of_code;
use rustgis_map::layout::{MAX_MEASURED_STEP, MIN_MEASURED_STEP};

/// A north arrow's: when it is drawn, and its look as `layout.update` takes it.
const NORTH_ARROW_KEYS: &[&str] = &["show", "style", "fill", "outline"];

/// The options object `v` given as `key`, without its `null`s, which leave the default; a key
/// not in `keys` is refused.
fn options(key: &str, v: &Value, keys: &[&str]) -> Result<Option<Value>, String> {
    let Some(given) = v.as_object() else { return Ok(None) };
    if let Some(other) = given.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(format!("{key} takes no \"{other}\" (it reads {})", keys.join(", ")));
    }
    let given: serde_json::Map<String, Value> = given.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect();
    Ok(Some(Value::Object(given)))
}

/// The part `key` of `p`, `default` unless given: `None` for `"none"`, else `default` with what
/// `set` reads from its options.
fn part<T>(p: &Value, key: &str, keys: &[&str], default: T, set: impl FnOnce(&Value, T) -> Result<T, String>) -> Result<Option<T>, String> {
    let Some(v) = p.get(key).filter(|v| !v.is_null()) else { return Ok(Some(default)) };
    if v.as_str().is_some_and(|t| t.trim() == "none") {
        return Ok(None);
    }
    match options(key, v, keys)? {
        Some(o) => set(&o, default).map(Some),
        None => Err(format!("{key} is \"none\" or an object with any of {}", keys.join(", "))),
    }
}

/// The map frame's grid: `default` with the `"grid"` options over it, or none. A graticule given
/// no step keeps the default's, which the reference text says.
pub(super) fn publication_grid(p: &Value, default: Grid) -> Result<Option<Grid>, String> {
    let step = default.step;
    part(p, "grid", GRID_OPTION_KEYS, default, |o, base| {
        let mut grid = grid_params(o, base)?;
        // The keys only the other kind of grid reads: a graticule draws degrees, a measured grid
        // its system's units.
        let (kind, unread): (&str, &[&str]) = match grid.kind {
            GridKind::Graticule => ("a graticule", &["crs", "short", "mgrs"]),
            GridKind::Measured => ("a measured grid", &["format", "hemisphere"]),
        };
        if let Some(key) = unread.iter().find(|key| o.get(**key).is_some()) {
            return Err(format!("grid takes no \"{key}\" for {kind}"));
        }
        if grid.kind == GridKind::Graticule && grid.step <= 0.0 {
            grid.step = step;
        }
        Ok(grid)
    })
}

/// What a publication's reference says of its measured grid (#4530).
pub(super) struct MeasuredSaid {
    /// What the line calls it, with its system when that isn't the map's.
    pub(super) name: String,
    /// What `{grid}` reads: its step, and its step across when it has one of its own.
    pub(super) step: String,
}

/// A measured grid's system at `at` (longitude/latitude), and the code that names it.
fn grid_system(map: &Map, g: &Grid, at: Coord) -> Option<(Crs, String)> {
    let crs = crate::render::layout::measured_crs(g, map, at)?;
    // The map's own system is held as its definition: named by the map's code.
    let code = if g.crs.is_none() && crs.epsg() == 0 { map.projection.code() } else { crs.label() };
    Some((crs, code))
}

/// Gives a measured grid without a step one for an area `span_m` ground metres across, as a
/// graticule gets one by the extent, and says what the reference reads. `None`, the grid as it
/// was, for a graticule, one without a system, or a step so fine that drawing would widen it.
pub(super) fn measured_said(
    map: &Map,
    grid: Option<&mut Grid>,
    at: Coord,
    span_m: f64,
    language: SheetLanguage,
    comma: bool,
) -> Option<MeasuredSaid> {
    let grid = grid.filter(|g| g.kind == GridKind::Measured)?;
    let (crs, code) = grid_system(map, grid, at)?;
    let unit = crs.metres_per_unit();
    let span = span_m / unit;
    if !(span.is_finite() && span > 0.0) {
        return None;
    }
    let drawn = |step: f64| span / step <= MAX_MEASURED_LINES;
    let step = if grid.step > 0.0 {
        grid.step
    } else {
        let step = nice_step(span, MIN_MEASURED_STEP);
        // (MGRS's squares are drawn whole at most 100 km apart, as the renderer picks.)
        if grid.mgrs { step.min(100_000.0) } else { step.min(MAX_MEASURED_STEP) }
    };
    let across = grid.step_y.filter(|_| !grid.mgrs);
    if !(drawn(step) && across.is_none_or(drawn)) {
        return None;
    }
    grid.step = step;
    let utm = Crs::parse_coded(&code).ok().and_then(|c| utm_of_code(u32::from(c.epsg()))).is_some();
    let mut name = match (grid.mgrs, utm) {
        (true, _) => language.mgrs_grid,
        (false, true) => language.utm_grid,
        (false, false) => language.grid,
    }
    .to_string();
    // The line's datum is the map's, so a grid in another system names its own.
    if grid.crs.is_some() && map.own_system() != Some(crs) && code != map.projection.code() {
        name = format!("{name} ({code})");
    }
    let length = |v: f64| length_text(v, unit, comma);
    let step = across.map_or_else(|| length(step), |y| format!("{} × {}", length(step), length(y)));
    Some(MeasuredSaid { name, step })
}

/// The answer's `"grid"` for a measured grid the reference names, its system as the frame centred
/// on `at` draws it.
pub(super) fn measured_answer(map: &Map, g: &Grid, at: Coord) -> Option<Value> {
    let (_, code) = grid_system(map, g, at)?;
    let mut answer = serde_json::Map::new();
    answer.insert("type".into(), json!(g.kind.code()));
    answer.insert("crs".into(), json!(code));
    answer.insert("step".into(), json!(g.step));
    if let Some(y) = g.step_y.filter(|_| !g.mgrs) {
        answer.insert("stepY".into(), json!(y));
    }
    Some(Value::Object(answer))
}

/// A measured grid's step as the reference prints it: `500 m`, `2,5 km` or `5000 ft`.
fn length_text(v: f64, metres_per_unit: f64, comma: bool) -> String {
    let number = |v: f64| {
        let text = ((v * 1000.0).round() / 1000.0).to_string();
        if comma { text.replace('.', ",") } else { text }
    };
    if (metres_per_unit - 1.0).abs() < 1e-9 {
        if v >= 1000.0 { format!("{} km", number(v / 1000.0)) } else { format!("{} m", number(v)) }
    } else if (metres_per_unit - 0.3048).abs() < 1e-5 {
        // (Feet, international or US survey.)
        format!("{} ft", number(v))
    } else {
        format!("{} units", number(v))
    }
}

/// The scale bar, its text `text_pt` points unless `"scaleBar"` says otherwise, or none. Its
/// frame is set once there is one.
pub(super) fn publication_scale_bar(p: &Value, text_pt: f64) -> Result<Option<ElementKind>, String> {
    let mut default = ElementKind::scale_bar(0);
    if let ElementKind::ScaleBar { text_size, .. } = &mut default {
        *text_size = text_pt;
    }
    // Its options as `layout.update` takes them.
    let keys: Vec<&str> = SCALE_BAR_LOOK_KEYS.iter().chain(&SCALE_BAR_KEYS).copied().collect();
    part(p, "scaleBar", &keys, default, |o, base| Ok(restyle(&base, o)?.unwrap_or(base)))
}

/// When a publication draws its north arrow, and the arrow: `Some(true)` always ("always"),
/// `Some(false)` never ("none"), `None` left to the extent ("auto", the default: none at a
/// continental span, #1379). An object gives its look, with "show" for when. Its frame is set once
/// there is one.
pub(super) fn publication_north_arrow(p: &Value) -> Result<(Option<bool>, ElementKind), String> {
    let refused = || format!("northArrow is \"auto\", \"always\" or \"none\", or an object with any of {}", NORTH_ARROW_KEYS.join(", "));
    let arrow = ElementKind::north_arrow(0);
    let Some(v) = p.get("northArrow").filter(|v| !v.is_null()) else { return Ok((None, arrow)) };
    if let Some(o) = options("northArrow", v, NORTH_ARROW_KEYS)? {
        let show = match o.get("show").map(|v| v.as_str().map(str::trim)) {
            None | Some(Some("auto")) => None,
            Some(Some("always")) => Some(true),
            Some(_) => return Err("northArrow's show is \"auto\" or \"always\"; \"northArrow\": \"none\" leaves it out".into()),
        };
        let arrow = restyle(&arrow, &o)?.unwrap_or(arrow);
        return Ok((show, arrow));
    }
    match v.as_str().map(str::trim) {
        Some("auto") => Ok((None, arrow)),
        Some("always") => Ok((Some(true), arrow)),
        Some("none") => Ok((Some(false), arrow)),
        _ => Err(refused()),
    }
}

/// A legend's: its title, its columns and the layers it leaves out.
const LEGEND_KEYS: &[&str] = &["title", "columns", "exclude"];

/// What `"legend"` sets of a publication's legend; the default has no title, takes the columns the
/// placement picks and leaves out no layer but the context ones.
#[derive(Default)]
pub(super) struct PublicationLegend {
    pub(super) title: String,
    pub(super) columns: Option<usize>,
    /// The layers asked to be left out, as `map` spells them.
    pub(super) exclude: Vec<String>,
}

/// The legend of a publication of `map`, as `"legend"` sets it up, or none.
pub(super) fn publication_legend(p: &Value, map: &Map) -> Result<Option<PublicationLegend>, String> {
    part(p, "legend", LEGEND_KEYS, PublicationLegend::default(), |o, base| {
        let title = match o.get("title") {
            None => base.title,
            Some(v) => crate::cmd::within("title", "a legend's title", v.as_str().ok_or("title is text")?, 200)?,
        };
        // A blank title is none, rather than an empty line over the rows.
        let title = if title.trim().is_empty() { String::new() } else { title };
        let exclude = o.get("exclude").map(|v| excluded_layers(map, v)).transpose()?.unwrap_or_default();
        Ok(PublicationLegend { title, columns: legend_columns_param(o)?, exclude })
    })
}

impl PublicationLegend {
    /// The layers the legend leaves out: those asked, and the `context` ones, none of them among
    /// those asked. The asked ones go first, as a loaded project cuts a list past
    /// `MAX_LEGEND_EXCLUDED` at its end.
    pub(super) fn left_out(&self, context: &[String]) -> Vec<String> {
        [&self.exclude, context].concat()
    }

    /// The legend's size in each number of columns the placement tries, in mm, its text `text_pt`
    /// points, at the renderer's scale denominator `scale`, with its title when it has rows. A
    /// legend asked for some columns has that size in every one, so the placement has no other to
    /// pick. `None` when a listed layer's complete source can't be read.
    pub(super) fn sizes(
        &self,
        map: &mut Map,
        scale: f64,
        context: &[String],
        text_pt: f64,
    ) -> Option<[(f64, f64); PUBLICATION_LEGEND_COLUMNS]> {
        let sizes = self.rows_sizes(map, scale, context, text_pt)?;
        if self.title.is_empty() {
            return Some(sizes);
        }
        let title_w = crate::render::layout::legend_title_width_mm(&self.title, text_pt);
        let title_h = crate::render::layout::legend_title_mm(text_pt);
        Some(sizes.map(|(w, h)| if h > 0.0 { (w.max(title_w), h + title_h) } else { (w, h) }))
    }

    /// [`PublicationLegend::sizes`] of the rows alone, without the title.
    pub(super) fn rows_sizes(
        &self,
        map: &mut Map,
        scale: f64,
        context: &[String],
        text_pt: f64,
    ) -> Option<[(f64, f64); PUBLICATION_LEGEND_COLUMNS]> {
        use crate::render::layout::{LegendAsked, legend_size_asked_mm, legend_sizes_in_columns_mm};
        let exclude = self.left_out(context);
        let labels = Default::default();
        let sizes = match self.columns {
            None => legend_sizes_in_columns_mm(map, scale, false, false, (false, text_pt), (&exclude, &labels))?,
            Some(columns) => {
                let asked = LegendAsked {
                    all_classes: false,
                    hide_other: false,
                    show_no_data: false,
                    layer_names: true,
                    text_size: text_pt,
                    exclude: &exclude,
                    layer_order: &[],
                    column_breaks: &[],
                    one_row: false,
                    labels: &labels,
                    class_labels: &rustgis_map::layout::ClassLabels::NONE,
                    hidden_classes: &rustgis_map::layout::HiddenClasses::NONE,
                    headings: &[],
                    class_details: None,
                    patches: &rustgis_map::layout::LegendPatches::NONE,
                    show_counts: false,
                    sizes: Default::default(),
                    patch: (rustgis_map::layout::LEGEND_PATCH_WIDTH_PT, rustgis_map::layout::LEGEND_PATCH_HEIGHT_PT),
                    font: Default::default(),
                    styles: Default::default(),
                    wrap: None,
                    ground: None,
                };
                [legend_size_asked_mm(map, scale, &asked, columns)?; PUBLICATION_LEGEND_COLUMNS]
            }
        };
        Some(sizes)
    }
}
