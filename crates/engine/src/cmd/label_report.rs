//! `labels.report` (#4883): which names the map placed and which it left out, in the view or in a
//! layout's map frame, counted by layer and class, for a script or an agent that has to check its
//! own map. It places the labels as the view or the frame draws them (on a copy that can't fetch)
//! and changes nothing: no Undo step, nothing marked as changed.
//!
//! The work grows with the map (it draws one frame of its vector layers), so the app prepares it
//! on its thread with progress and Cancel ([`prepare_report`]), as Convert To Annotation prepares
//! its placement; a script or the command line places the labels where the command runs. The
//! answer is the map as it was when the command was asked, whatever changes while it is drawn:
//! the command has nothing to apply that could go stale.

use std::collections::BTreeMap;

use rustgis_data::loss::{LossCode, Note};
use rustgis_map::{LabelKey, Layer, Map};
use serde_json::{Value, json};

use super::labels::{drawn_alone, has_label_text, number, place_limit, screen_lonlat, too_many_to_place};
use crate::{CmdResult, CommandSpec as C, Session};

/// The key the answer prepared on a thread is taken by.
const KEY: &str = "labels.report";

/// The most unplaced (or placed) names listed, and how many are without `limit`.
const MOST_LISTED: usize = 2000;
const LISTED: usize = 100;

/// The sides of a view `width` and `height` may give (pixels).
const SIDES: std::ops::RangeInclusive<f64> = 64.0..=8192.0;

/// The most characters of a name listed: a longer one is cut, with an ellipsis.
const MOST_NAME_CHARS: usize = 200;

pub(super) fn command() -> C {
    C::new("labels.report", "Label Report", "Labeling › Map Labeling", report)
        .read_ahead("Label Report", false, prepare_report)
        .roles(&[])
        .effects(crate::policy::Effects::NONE)
        .view()
        .params(
            r#"{"layer"?: name|id|[names or ids] (none: every visible layer whose labels are on), "layout"?: name|index (the map frame of that layout, drawn as its page draws it, its scale and size and its grid's labels taking out the names they cover; none: the map's view), "frame"?: name|id (with layout; none: its first map frame), "width"?: pixels (64 to 8192; the view's, not with layout; none: the map window's), "height"?: pixels (64 to 8192; the same), "limit"?: 1 to 2000 (the most names listed, of each list; 100), "placed"?: bool (also list the placed names with their centres; false) → {"layers": [{"layer", "class", "placed", "unplaced", "moved" (placed away from its feature by a callout or repel)}], "unplaced": [{"layer", "feature" (read_features's _id), "class", "text" (one line, at most 200 characters)}], "placed"?: [{"layer", "feature", "class", "text", "at": [longitude, latitude]}], "truncated": bool (a list was cut at limit)}; a name is a feature's label of one class, placed when any of its places is; it changes nothing, as the map draws the labels (paused, locked, tilted or not); the names of a tile style, graphics text and the graticule are not counted, nor are those removed as duplicates"#,
        )
}

/// What the answer is made of, taken where the command is asked.
struct Job {
    map: Map,
    /// The layers asked for, or those whose labels are on.
    layers: Vec<u32>,
    target: Target,
    limit: usize,
    placed: bool,
    /// What there is to draw the frame with ([`place_limit`]), asked on the app's thread.
    memory: usize,
}

enum Target {
    /// The map's view in a picture of this size.
    View((f64, f64)),
    /// A layout's map frame.
    Frame(Box<(rustgis_map::layout::Layout, rustgis_map::layout::Element)>),
}

/// A whole number from `lo` to `hi` given as a number or as text, `default` when not given.
fn whole(p: &Value, key: &str, (lo, hi): (usize, usize), default: usize) -> Result<usize, String> {
    let said = || format!("{key} must be a whole number from {lo} to {hi}");
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => number(v).filter(|n| n.fract() == 0.0 && (lo as f64..=hi as f64).contains(n)).map(|n| n as usize).ok_or_else(said),
    }
}

/// A side of the view in pixels, given as a number or as text.
fn side(p: &Value, key: &str) -> Result<Option<f64>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => number(v)
            .filter(|n| SIDES.contains(n))
            .map(Some)
            .ok_or_else(|| format!("{key} must be a number of pixels from {} to {}", SIDES.start(), SIDES.end())),
    }
}

impl Job {
    fn of(s: &Session, p: &Value) -> Result<Job, String> {
        let limit = whole(p, "limit", (1, MOST_LISTED), LISTED)?;
        let placed = match p.get("placed") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("placed must be true or false".into()),
        };
        let (width, height) = (side(p, "width")?, side(p, "height")?);
        let layout = p.get("layout").is_some_and(|v| !v.is_null());
        if layout && (width.is_some() || height.is_some()) {
            return Err("width and height size the view; a layout frame has its own size".into());
        }
        let (map, target) = if layout {
            let (layout, frame, map) = super::layout::frame_for_labels(s, p)?;
            (map, Target::Frame(Box::new((layout, frame))))
        } else {
            let size = (width.unwrap_or(s.view_size.0), height.unwrap_or(s.view_size.1));
            (s.map().detached(), Target::View(size))
        };
        if map.label_display.paused {
            return Err("the map's labels are paused, so it draws none: turn Pause off first (labels.pause)".into());
        }
        let scale = map.scale();
        let asked = p.get("layer").is_some_and(|v| !v.is_null());
        let layers = if asked {
            let ids = named(&map, p.get("layer").unwrap_or(&Value::Null))?;
            for id in &ids {
                let l = map.layer(*id).ok_or("no such layer")?;
                if l.raster.is_some() || !l.labels.enabled {
                    return Err(format!("{}: its labels are off, so the map draws none of its names (labels.enable)", l.name));
                }
                if !has_label_text(l, scale) {
                    return Err(format!("{}: it has no label field", l.name));
                }
            }
            map.layers.iter().filter(|l| ids.contains(&l.id)).map(|l| l.id).collect()
        } else {
            map.layers.iter().filter(|l| l.visible && l.raster.is_none() && l.labels.enabled).map(|l| l.id).collect::<Vec<_>>()
        };
        if layout && let Some(l) = layers.iter().filter_map(|id| map.layer(*id)).find(|l| l.is_streamed()) {
            return Err(format!(
                "{} is read in place, so the features this frame shows aren't read: load it whole first (layer.loadAll)",
                l.name
            ));
        }
        Ok(Job { map, layers, target, limit, placed, memory: place_limit() })
    }
}

/// The most layers a list may name.
const MOST_LAYERS: usize = 10_000;

/// The layers of `map` that `layer` gives: one by name or id, or a list of them.
fn named(map: &Map, layer: &Value) -> Result<Vec<u32>, String> {
    let one = |v: &Value| -> Result<u32, String> {
        if !(v.is_number() || v.is_string()) {
            return Err("each layer is a name or an id".into());
        }
        super::given_layer(map, &json!({"layer": v}), "layer").ok_or("each layer is a name or an id")?.map(|l| l.id)
    };
    match layer {
        Value::Array(list) if list.is_empty() => Err("name at least one layer (\"layer\")".into()),
        Value::Array(list) if list.len() > MOST_LAYERS => Err(format!("at most {MOST_LAYERS} layers at a time")),
        Value::Array(list) => {
            let mut ids = Vec::new();
            for v in list {
                let id = one(v)?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Ok(ids)
        }
        v => Ok(vec![one(v)?]),
    }
}

/// What the thread made: the answer, or why there is none, and what the drawing said that bears
/// on it.
struct ReportAhead {
    answer: Result<Value, String>,
    said: Vec<Note>,
}

/// The count made ahead by the app, on its read queue.
fn prepare_report(s: &mut Session, p: &Value, _: super::reads::ReadContext) -> Result<super::reads::Preparation, String> {
    let job = Job::of(s, p)?;
    Ok(super::reads::Preparation { work: Some(super::reads::ahead("Label Report", KEY.into(), move || made(job))), ..Default::default() })
}

fn made(job: Job) -> ReportAhead {
    let (answer, said) = rustgis_render::shadows_said(|| count(job));
    // Only what bears on where the labels are: the drawing's other approximations (a dashed line
    // drawn solid) are of a picture that is thrown away.
    let said = said.notices.into_iter().filter(|n| n.loss == Some(LossCode::ApproximatedLabelRepel)).collect();
    ReportAhead { answer, said }
}

fn report(s: &mut Session, p: &Value) -> CmdResult {
    let done = match super::reads::take::<ReportAhead>(s, KEY) {
        Some(done) => done,
        // A script or the command line places the labels here.
        None => made(Job::of(s, p)?),
    };
    for note in done.said {
        s.say_warning(note.prefixed("The labels"));
    }
    done.answer
}

/// What a name came to: placed (where, and whether a callout or repel moved it) or left out.
struct Name {
    placed: Option<(f32, f32)>,
    moved: bool,
    text: String,
}

/// Draws the frame, and answers from what its placement did.
fn count(job: Job) -> Result<Value, String> {
    let Job { mut map, layers, target, limit, placed, memory } = job;
    drawn_alone(&mut map, None);
    if too_many_to_place(&map, None, memory)? {
        return Err(
            "the map's vector layers hold more features than there is memory to place labels for; filter the layers or zoom in first"
                .into(),
        );
    }
    // The drawing looks at Cancel itself: a frame it gave up is a cancelled run, not a failed one.
    let gave_up = |why: Option<String>| {
        rustgis_data::progress::check()
            .err()
            .map_or_else(|| why.unwrap_or_else(|| "the labels couldn't be placed; try again".into()), |e| e.to_string())
    };
    let (census, camera, size) = match target {
        Target::View((width, height)) => {
            let camera = map.camera;
            let view = rustgis_render::View { width, height, pixels_per_point: 1.0, camera, sky: false };
            let (frame, census) = rustgis_render::label_census(|| rustgis_render::render_offscreen(&mut map, &view));
            frame.ok_or_else(|| gave_up(None))?;
            (census, camera, (width, height))
        }
        Target::Frame(frame) => {
            let (layout, element) = *frame;
            rustgis_render::layout::frame_labels(&layout, &element, &mut map).map_err(|e| gave_up(Some(e)))?
        }
    };
    let globe = map.projection.is_globe().then(|| rustgis_map::Globe::new(&camera, size.0, size.1));
    // Each name once, whatever its repeats along a line: placed when any of them is.
    let wanted: Vec<&Layer> = map.layers.iter().filter(|l| layers.contains(&l.id)).collect();
    let mut names: BTreeMap<(usize, usize, u64), Name> = BTreeMap::new();
    let place_of = |key: LabelKey| wanted.iter().position(|l| l.id == key.0).map(|at| (at, key.2, key.1));
    for p in &census.placed {
        let Some(at) = place_of(p.key) else { continue };
        let name = names.entry(at).or_insert_with(|| Name { placed: None, moved: false, text: p.text.clone() });
        name.moved |= p.moved;
        if name.placed.is_none() || p.key.3 == 0 {
            name.placed = Some((p.x, p.y));
            name.text = p.text.clone();
        }
    }
    for l in &census.left_out {
        if let Some(at) = place_of(l.key) {
            names.entry(at).or_insert_with(|| Name { placed: None, moved: false, text: l.text.clone() });
        }
    }
    let mut counted = Vec::new();
    for (at, layer) in wanted.iter().enumerate() {
        for (class, c) in layer.labels.in_order().enumerate().filter(|(_, c)| c.visible) {
            let mine = names.range((at, class, 0)..=(at, class, u64::MAX));
            let (mut yes, mut no, mut moved) = (0usize, 0usize, 0usize);
            for (_, n) in mine {
                match n.placed {
                    Some(_) => {
                        yes += 1;
                        moved += usize::from(n.moved);
                    }
                    None => no += 1,
                }
            }
            counted.push(json!({"layer": layer.name, "class": c.name, "placed": yes, "unplaced": no, "moved": moved}));
        }
    }
    let name_of = |at: usize, class: usize| -> (String, String) {
        let layer = wanted.get(at);
        let class = layer.and_then(|l| l.labels.in_order().nth(class)).map(|c| c.name.clone()).unwrap_or_default();
        (layer.map(|l| l.name.clone()).unwrap_or_default(), class)
    };
    let cut = |text: &str| -> String {
        if text.chars().count() > MOST_NAME_CHARS {
            text.chars().take(MOST_NAME_CHARS).chain(std::iter::once('…')).collect()
        } else {
            text.to_string()
        }
    };
    let mut truncated = false;
    let mut unplaced = Vec::new();
    let mut listed_placed = Vec::new();
    for (&(at, class, feature), n) in &names {
        let (layer, class) = name_of(at, class);
        match n.placed {
            None => {
                if unplaced.len() >= limit {
                    truncated = true;
                    continue;
                }
                unplaced.push(json!({"layer": layer, "feature": feature, "class": class, "text": cut(&n.text)}));
            }
            Some((x, y)) if placed => {
                if listed_placed.len() >= limit {
                    truncated = true;
                    continue;
                }
                let lonlat = screen_lonlat(&map, &camera, size, globe.as_ref(), (f64::from(x), f64::from(y))).filter(|c| c.is_finite());
                let Some(c) = lonlat else { continue };
                listed_placed.push(json!({"layer": layer, "feature": feature, "class": class, "text": cut(&n.text), "at": [c.x, c.y]}));
            }
            Some(_) => {}
        }
    }
    let mut answer = json!({"layers": counted, "unplaced": unplaced, "truncated": truncated});
    if placed {
        answer["placed"] = Value::Array(listed_placed);
    }
    Ok(answer)
}
